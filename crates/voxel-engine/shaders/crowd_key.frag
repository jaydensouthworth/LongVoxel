#version 460
#ifdef CLIP_KEY
#extension GL_EXT_mesh_shader : require
#extension GL_GOOGLE_include_directive : enable
#include "crowd_samples.glsl"
#define CLUSTER
layout(location=3) flat perprimitiveEXT in int maskCode;
#else
layout(early_fragment_tests) in;
#endif
#ifndef CLUSTER
layout(location=3) flat in uint keyBase;
#endif
layout(location=0) out vec4 outColor;
void main() {
#ifdef CLIP_KEY
    gl_SampleMask[0]=coveredSamples(maskCode);
#endif
#ifdef CLUSTER
    outColor=unpackUnorm4x8(uint(gl_PrimitiveID));
#else
    outColor=unpackUnorm4x8(keyBase+(uint(gl_PrimitiveID)>>1u));
#endif
}
