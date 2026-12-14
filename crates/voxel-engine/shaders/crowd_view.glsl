#include "frame.glsl"
#include "body_depth.glsl"
#include "crowd.glsl"
#include "crowd_sun.glsl"

layout(location=0) out vec3 relative;
layout(location=1) out vec2 uv;
layout(location=2) flat out uint imageOffset;
layout(location=6) out float visibility;
#ifdef CROWD_SHADOW
layout(location=3) flat out vec4 floorPlane;
#else
layout(location=3) flat out uint style;
layout(location=4) flat out vec2 heading;
layout(location=5) flat out vec3 eye;
#include "crowd_cover.glsl"
#endif

void main() {
    Unit u = units[gl_InstanceIndex];
    vec3 center = u.position + vec3(0,cp.centerY*u.scale,0);
#ifdef CROWD_SHADOW
    vec3 toward = pc.sun.xyz;
    vec2 slope = unpackSnorm2x16(u.gradient & ~1u);
    vec3 normal = vec3(-slope.x, 1., -slope.y);
    floorPlane = vec4(normal, -dot(normal,u.position));
#else
    vec3 toward = normalize(-center);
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
#endif
    visibility = sunVisibility(u.position + vec3(0,mix(0.2,1.8,vertexHeight)*cp.centerY*u.scale,0));
    gl_Position = projectPoint(relative);
}
