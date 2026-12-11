#version 460
layout(location=0) in vec2 tile;
layout(location=1) flat in vec4 color;
layout(location=2) flat in uvec4 mask;
layout(location=0) out vec4 outColor;
void main() {
    ivec2 p = clamp(ivec2(tile), ivec2(0), ivec2(3));
    float alpha = float((mask[p.y] >> (8 * p.x)) & 255u) / 255.;
    outColor = vec4(color.rgb, color.a * alpha);
}
