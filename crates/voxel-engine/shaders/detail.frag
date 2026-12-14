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
    // Mixed coverage needs no extra contrast. At a turn in a thin
    // edge, reconstruct along its tangent. Eight neighbours distinguish
    // a step from a straight edge, lettering, or an isolated glint.
    float detail = smoothstep(0.018,0.085,span)*(1.-smoothstep(0.13,0.32,span));
    vec3 boost = clamp(1.28*diff,min(lo-c,vec3(0.)),max(hi-c,vec3(0.)));
    vec3 result = c + amount*detail*boost;
    if (span > 0.072) {
        float nw = dot(tap(p + ivec2(-1,-1)),y);
        float ne = dot(tap(p + ivec2( 1,-1)),y);
        float sw = dot(tap(p + ivec2(-1, 1)),y);
        float se = dot(tap(p + ivec2( 1, 1)),y);
        float column = dot(b-a,y), row = dot(e-d,y);
        vec2 gradient = vec2(ne+se-nw-sw+2.*row,sw+se-nw-ne+2.*column);
        vec2 g = abs(gradient);
        bool vertical = g.x>g.y;
        float peak = max(g.x,g.y);
        float slope = min(g.x,g.y)/max(0.0001,peak);
        vec3 tangent = vertical ? (a+b) : (d+e);
        float along = abs(vertical ? column : row);
        float coherence = smoothstep(0.9,2.8,peak/span);
        float corner = min(1., min(slope*3.,1.)*along/span*1.44);
        // Horizontal or vertical runs have zero turn and stay sharp.
        float strength = min(1.,amount*2.) * coherence * corner * smoothstep(0.072,0.218,span);
        result = mix(result,0.5*tangent,strength*(0.59-0.13*slope));
    }
    outColor = vec4(result, centre.a);
}
