#version 460
layout(location=0) in vec2 origin;
layout(location=1) in vec2 across;
layout(location=2) in vec2 down;
layout(location=3) in vec4 ink;
layout(location=4) in uvec4 coverage;
layout(location=5) in uint kind;
layout(location=0) out vec2 tile;
layout(location=1) out vec4 color;
layout(location=2) flat out uvec4 mask;
layout(location=3) flat out uint mode;
layout(push_constant) uniform View { vec2 pixelScale; uint srgb; } pc;
void main() {
    vec2 uv = vec2(gl_VertexIndex & 1, gl_VertexIndex >> 1);
    gl_Position = vec4((origin + across * uv.x + down * uv.y) * pc.pixelScale - 1., 0., 1.);
    tile = uv * 4.;
    color = ink;
    if (kind==2u && uv.y>0.) color=unpackUnorm4x8(coverage.x);
    if (pc.srgb != 0u && kind!=1u)
        color.rgb = mix(color.rgb / 12.92, pow((color.rgb + 0.055) / 1.055, vec3(2.4)), greaterThan(color.rgb, vec3(0.04045)));
    mode=kind|(pc.srgb<<8u);
    mask = coverage;
}
