#version 460
#extension GL_GOOGLE_include_directive : enable
#include "frame.glsl"
#include "mesh_pass.glsl"
#include "mesh_sun.glsl"

const vec2 corners[6] = vec2[6](
    vec2(0, 0), vec2(1, 0), vec2(1, 1),
    vec2(0, 0), vec2(1, 1), vec2(0, 1));

void main() {
    // Draw only the exit faces of the shadow volume. This also covers
    // a camera inside it, with one fragment per possible receiver.
    int face = gl_VertexIndex / 6;
    int axis = face >> 1;
    float side = float(face & 1);
    mat3 basis = meshSunBasis();
    vec3 lo = vec3(-pp.volume.w);
    vec3 hi = vec3(pp.volume.w) + vec3(0, 0, 8);
    vec3 c;
    c[axis] = side;
    c[(axis + 1) % 3] = corners[gl_VertexIndex % 6].x;
    c[(axis + 2) % 3] = corners[gl_VertexIndex % 6].y;
    vec3 local = mix(lo, hi, c);
    float plane = dot(pp.volume.xyz, basis[axis]) + local[axis];
    if (plane * (side * 2.0 - 1.0) <= 0.0) {
        gl_Position = vec4(2, 2, 2, 1);
        return;
    }
    vec3 p = pp.volume.xyz + basis * local;
    vec2 v = vec2(dot(p, pc.right.xyz), -dot(p, pc.up.xyz));
    float forward = dot(p, pc.forward.xyz);
    gl_Position = vec4(v / (pc.params.x * vec2(pc.params.y, 1.)), forward, forward);
}
