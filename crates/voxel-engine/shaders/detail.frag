#version 460
// Display only. One source pixel per output pixel. All channels have
// already been tone mapped. Don't sharpen the foreground, the UI or
// the next frame's history.
layout(binding = 0, rgba16f) uniform readonly image2D resolved;
layout(push_constant) uniform Detail { ivec2 origin; float amount; };
layout(location=0) out vec4 outColor;

vec3 tap(ivec2 p) {
    return imageLoad(resolved,clamp(p,ivec2(0),imageSize(resolved)-1)).rgb;
}

void main() {
    ivec2 p = ivec2(gl_FragCoord.xy) - origin;
    vec4 centre = imageLoad(resolved,p);
    vec3 c = centre.rgb;
    vec3 a = tap(p+ivec2(0,-1)), b = tap(p+ivec2(0,1));
    vec3 d = tap(p+ivec2(-1,0)), e = tap(p+ivec2(1,0));
    vec3 average = (a+b+d+e)*0.25;
    vec3 hi = max(max(a,b),max(d,e));
    vec3 lo = min(min(a,b),min(d,e));
    vec3 diff = c - average;
    const vec3 y = vec3(0.25,0.625,0.125);
    float span = dot(hi-lo,y);
    // Ignore flat patches (including their residual noise) and preserve
    // the subpixel coverage of high-contrast silhouettes. A one-pixel
    // outlier cannot create a halo outside the local colour range.
    float detail = smoothstep(0.023,0.105,span)*(1.-smoothstep(0.20,0.54,span));
    vec3 boost = clamp(1.55*diff,min(lo-c,vec3(0.)),max(hi-c,vec3(0.)));
    outColor = vec4(c + amount*detail*boost, centre.a);
}
