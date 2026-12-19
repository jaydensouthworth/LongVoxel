#version 460
#extension GL_EXT_buffer_reference : require
#extension GL_EXT_buffer_reference_uvec2 : require
layout(location=0) in vec2 tile;
layout(location=1) in vec4 color;
layout(location=3) flat in uint mode;
layout(location=2) flat in uvec4 mask;
layout(location=0) out vec4 outColor;
// Immutable four-byte pixels. Slot-local addresses are assigned only
// after the previous use of the streaming buffer has retired.
layout(buffer_reference, std430, buffer_reference_align=4) readonly buffer Image {
    uint pixels[];
};
vec4 sampleIcon(ivec2 p) {
    uvec2 ij=uvec2(clamp(p,ivec2(0),ivec2(mask.xy)-1));
    return unpackUnorm4x8(Image(mask.zw).pixels[ij.y*mask.x+ij.x]);
}
void main() {
    uint kind=mode&255u;
    if(kind==2u) {
        outColor=color;
        return;
    }
    if(kind==1u) {
        vec2 q=tile*(vec2(mask.xy)*.25)-.5;
        ivec2 p=ivec2(floor(q));
        vec2 uv=fract(q);
        // Interpolate in premultiplied display colour. Transparent
        // neighbours cannot stain a light contour with a black fringe.
        vec4 a=mix(sampleIcon(p),sampleIcon(p+ivec2(1,0)),uv.x);
        vec4 b=mix(sampleIcon(p+ivec2(0,1)),sampleIcon(p+1),uv.x);
        vec4 c=mix(a,b,uv.y);
        vec3 rgb=c.rgb*(color.rgb/max(c.a,1.e-7));
        if ((mode>>8u)!=0u)
            rgb = mix(rgb / 12.92, pow((rgb + 0.055) / 1.055, vec3(2.4)), greaterThan(rgb, vec3(0.04045)));
        outColor=vec4(rgb,c.a*color.a);
        return;
    }
    ivec2 p = clamp(ivec2(tile), ivec2(0), ivec2(3));
    float alpha = float((mask[p.y] >> (8 * p.x)) & 255u) / 255.;
    outColor = vec4(color.rgb, color.a * alpha);
}
