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

layout(location=0) centroid out vec3 relative;
layout(location=1) centroid out vec3 normal;
layout(location=2) flat out uint material;
layout(location=3) flat out uint style;
layout(location=4) out float occlusion;
layout(location=5) flat out float coverage;
layout(location=6) out float visibility;
#include "crowd_cover.glsl"
#ifdef NEAR_RECEIVE
layout(location=8) out vec3 localPoint;
layout(location=9) out vec2 cornerUV;
#endif
layout(std430, set=1,binding=4) readonly buffer LivePoses {vec4 live[];};

float layer(uint bits, vec2 at) {
    vec4 v = vec4((uvec4(bits) >> uvec4(0,1,2,3)) & 1u);
    vec2 x = mix(v.xz,v.yw,at.x);
    return mix(x.x,x.y,at.y);
}

float unitSun(vec3 center, vec2 extent, uint actor) {
    if (pc.sun.y<=0. || (!hasPaint() && dot(normal,pc.sun.xyz)<=0.)) return 0.;
    if (vertexSun(center,extent)) return sunVisibility(relative);
    vec3 t = clamp((relative-center)/sunExtent(extent) * 0.5 + 0.5,0.,1.);
    float y = t.y*7.;
    uint low = min(uint(y),6u);
    uint bits = sunlight[actor] >> (low*4u);
    return mix(layer(bits,t.xz),layer(bits>>4u,t.xz),y-float(low));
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
    vec3 point = position;
    uint profile = 0xffffffffu;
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
    }
    Unit u = units[index];
    uint part = (face>>16u)&255u;
    vec3 n = vec3(0), at;
    uint axis = (face>>9u)&3u;
    n[axis] = (face&256u) != 0u ? 1. : -1.;
    if ((face>>24u)!=0u) {
        // Tangent components in eighths, in cyclic axis order.
        vec2 uv = vec2(bitfieldExtract(int(face),24,4),bitfieldExtract(int(face),28,4)) * 0.125;
        n[axis] *= sqrt(max(0., 1. - dot(uv,uv)));
        n[(axis+1u)%3u] = uv.x;
        n[(axis+2u)%3u] = uv.y;
    }
    if (component || (u.motion & 0x80000000u) != 0u) {
        if (profile != 0xffffffffu) {
            // Three cross sections before the ordinary rigid transform.
            // Derivative of XZ with respect to Y supplies the shear
            // terms in the inverse-transpose normal matrix.
            vec4 row = live[profile];
            shape.x = row.x;
            if (row.z==row.w) {
                // Rigid attachments can share one palette override.
                u.style = (u.style & 65536u) | (uint(row.y)<<17u) | uint(row.z);
            } else if (row.z>row.w) {
                // Smooth two-pose blend. The derivative of the weight
                // contributes to the Y column. Cofactors transform the
                // normal even through the joint's transition region.
                vec4 a = live[profile+1u], b = live[profile+2u], c = live[profile+3u];
                mat3 delta = mat3(a.xyz,b.xyz,c.xyz);
                vec3 movement = delta*point + vec3(a.w,b.w,c.w);
                float t = clamp((row.z-point.y)*row.y,0.,1.);
                float weight = t*t*(3.-2.*t);
                point += weight*movement;
                mat3 J = mat3(1.) + weight*delta;
                J[1] -= (6.*row.y*t*(1.-t))*movement;
                n = mat3(cross(J[1],J[2]),cross(J[2],J[0]),cross(J[0],J[1]))*n;
            } else if (row.y>row.w) {
                // Tilted sections, ordered bottom/middle/top in Z/W/Y.
                // Columns of the local Jacobian are the interpolated bar
                // vector and the change along the sweep at this X.
                bool upper = point.y>=row.w;
                vec2 span = upper ? row.wy : row.zw;
                uint first = profile+(upper ? 2u : 1u);
                vec4 a = live[first], b = live[first+1u];
                float invH = 1.0/(span.y-span.x);
                float t = (point.y-span.x)*invH;
                vec2 u = mix(a.zw,b.zw,t);
                vec2 p = a.xy + point.x*a.zw;
                vec2 v = (b.xy + point.x*b.zw - p)*invH;
                point.xy = p+v*(point.y-span.x);
                n = vec3(v.y*n.x-u.y*n.y, u.x*n.y-v.x*n.x, (u.x*v.y-u.y*v.x)*n.z);
            } else {
                bool upper = point.y>=row.z;
                vec2 span = upper ? row.zw : row.yz;
                uint first = profile+(upper ? 2u : 1u);
                vec4 a = live[first], b = live[first+1u];
                float dy = span.y-span.x;
                float t = clamp((point.y-span.x)/dy,0.,1.);
                vec4 xz = mix(a,b,t);
                vec4 delta = (b-a)/dy;
                n.xz /= xz.xy;
                if (point.y>=row.y && point.y<=row.w)
                    n.y -= dot(n.xz,point.xz*delta.xy+delta.zw);
                point.xz = point.xz*xz.xy+xz.zw;
            }
        }
        uint k = component ? offset+1u : cp.first + ((u.motion & 0xffffffu) + part)*3u;
        mat3x4 pose = mat3x4(live[k],live[k+1u],live[k+2u]);
        mat3 axes = mat3(pose);
        at = axes * point + vec3(pose[0].w, pose[1].w, pose[2].w);
        // Inverse transpose for scaled orthogonal axes. A hidden
        // piece has a zero transform, including its normal.
        vec3 lens = vec3(dot(axes[0],axes[0]),dot(axes[1],axes[1]),dot(axes[2],axes[2]));
        n = axes * (n / max(lens,vec3(1.e-10)));
        n *= inversesqrt(max(dot(n,n), 1e-15));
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
    visibility = unitSun(u.position+vec3(0.,shape.x,0.),shape.yz,index);
    sky = skyAt((relative.y-u.position.y-shape.x) / shape.z,index);
    gl_Position = projectPoint(relative);
    material = face&255u;
    style = u.style;
    coverage = sightCoverage(u.position);
#ifdef NEAR_RECEIVE
    localPoint = position;
    // Four successive corners share one facet. Keep any small
    // difference in dye on that facet as the geometry deforms.
    material |= (uint(gl_VertexIndex)>>2u)<<8u;
    // Surface extraction always emits four successive corners per quad.
    uint i = uint(gl_VertexIndex) & 3u;
    cornerUV = vec2(float(i==1u || i==2u),float(i>=2u));
#endif
#endif
}
