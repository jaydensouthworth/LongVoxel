#version 460
// The gases laid over the frame (gas.frag), a tile at a time: instance i
// is a square of GAS_TILE of the gases' picture's pixels each way, and
// is drawn only if there is gas in it - or in the pixels beside it, which
// those of the frame at its edge are read between.
//   (One triangle over the whole frame, at first, every pixel of it
// finding out for itself that there was no gas in it: 0.08 ms of a frame
// with a puff anywhere in sight.)

#extension GL_GOOGLE_include_directive : enable

#define GAS_LAYER_SET 1
#include "gaslayer.glsl"

layout(push_constant) uniform Pass {
    vec2 target; // size of the frame as it is shown, on the image drawn to (px)
    vec2 origin; // ... and where on that image its corner is
    uint bodies; // 1: bodies were drawn this frame
    uint across; // tiles to a row
} pp;

const int GAS_TILE = 8;

void main() {
    ivec2 size = textureSize(gasWhere, 0);
    ivec2 first = ivec2(gl_InstanceIndex % int(pp.across), gl_InstanceIndex / int(pp.across)) * GAS_TILE;
    // (how much the gas hides, read at corners between four of the
    // picture's pixels, two pixels apart: all of the tile's and one
    // more all round)
    float any = 0.0;
    for (int y = 0; y <= GAS_TILE; y += 2) {
        for (int x = 0; x <= GAS_TILE; x += 2) {
            any += textureLod(gasWhere, vec2(first + ivec2(x, y)) / vec2(size), 0.0).b;
        }
    }
    vec2 corner = vec2(first + ivec2(gl_VertexIndex & 1, gl_VertexIndex >> 1) * GAS_TILE) / vec2(size);
    gl_Position = any > 0.0 ? vec4(min(corner, vec2(1.0)) * 2.0 - 1.0, 0.0, 1.0) : vec4(2.0, 2.0, 2.0, 1.0);
}
