#version 460
#extension GL_GOOGLE_include_directive : enable
#include "frame.glsl"
// Display only. The resolved world is already tone mapped. Keep this
// reconstruction out of the foreground, UI and the next frame's history.
layout(binding = 0, rgba16f) uniform readonly image2D resolved;
layout(push_constant) uniform Detail {
    ivec2 origin;
    ivec2 source;
    ivec2 destination;
    float amount;
};
layout(location=0) out vec4 outColor;

vec3 tap(ivec2 p) {
    return imageLoad(resolved,clamp(p,ivec2(0),source-1)).rgb;
}

// Keys' cubic. Increase the negative lobes for detail and integrate
// over a wider footprint when reducing the image. The four central
// samples bound the result, even at a sunlit edge against deep shade.
vec4 kernel(float f, float scale) {
    float k = -.5 - (pc.colorShift.x != 0u ? .345 : .46) * amount;
    float g = 1. - f;
    vec4 w = vec4(k*f*g*g, ((k+2.)*f-(k+3.))*f*f+1.,
                  ((k+2.)*g-(k+3.))*g*g+1., k*f*f*g);
    if (scale > 1.) {
        vec4 x = abs(vec4(f+1.,f,g,g+1.));
        vec4 area = clamp(.5*(min(scale,3.)+1.)-x, 0., 1.);
        w = mix(w,area/dot(area,vec4(1.)), smoothstep(1.,2.15,scale));
    }
    return w;
}

vec3 resample(vec2 p) {
    vec2 scale = vec2(source) / vec2(destination);
    // Undo the colour grid's offset here, before drawing the actors
    // and UI. The filtered result never feeds the next frame.
    vec2 at = p * scale - .5 - unpackSnorm2x16(pc.colorShift.x);
    ivec2 base = ivec2(floor(at));
    vec2 f = fract(at);
    vec4 wx = kernel(f.x,scale.x), wy = kernel(f.y,scale.y);
    vec3 lo = vec3(1.), hi = vec3(0.);
    vec3 result = vec3(0.);
    for (int j=0; j<4; ++j) {
        vec3 row = vec3(0.);
        for (int i=0; i<4; ++i) {
            vec3 c = tap(base+ivec2(i,j)-1);
            if (i>0 && i<3 && j>0 && j<3) {
                lo = min(lo,c);
                hi = max(hi,c);
            }
            row += c*wx[i];
        }
        result += row*wy[j];
    }
    return clamp(result,lo,hi);
}

// At native size the four by four footprints of adjacent pixels differ
// by one column or row. Each lane loads nine samples and gets seven
// from its two neighbours. No filtered value or derivative is passed
// through another derivative. For display colours in [0,1], any two
// half-floats and their difference are exact multiples of 2^-24 that
// fit in a float, so adding the signed difference recovers the tap.
vec3 rawAt(ivec2 p) { return imageLoad(resolved,p).rgb; }

struct Row {
    vec3 edge;
    vec3 own;
    vec3 middle;
};

vec3 combine(Row row, vec3 other, vec4 w, bool first) {
    vec3 a = first ? row.edge : other;
    vec3 b = first ? row.own : row.middle;
    vec3 c = first ? row.middle : row.own;
    vec3 d = first ? other : row.edge;
    // Accumulate in the same order as the general filter.
    return fma(d,vec3(w.w),fma(c,vec3(w.z),fma(b,vec3(w.y),a*w.x)));
}

vec3 across(Row row, vec4 w, bool first) {
    vec3 other = row.own + (first ? 1. : -1.)*dFdxFine(row.own);
    return combine(row,other,w,first);
}

// Ordered by the first lane, each row goes from its outside edge
// through its own sample and the shared middle to the other lane's
// sample. The second lane sees the same pattern in reverse.
vec3 nativeAt(vec2 pixel, out bool aligned) {
    vec2 at = pixel - .5 - unpackSnorm2x16(pc.colorShift.x);
    ivec2 base = ivec2(floor(at));
    vec2 f = fract(at);
    vec4 wx = kernel(f.x,1.), wy = kernel(f.y,1.);
    ivec2 lane = ivec2(floor(gl_FragCoord.xy)) & 1;
    bvec2 first = equal(lane,ivec2(0));
    ivec2 edge = clamp(base + 3*lane - 1,ivec2(0),source-1);
    ivec2 own = clamp(base + lane,ivec2(0),source-1);
    ivec2 middle = clamp(base + 1 - lane,ivec2(0),source-1);
    ivec2 far = clamp(base + 2 - 3*lane,ivec2(0),source-1);

    // The horizontal neighbours need both of these centre-column
    // values. Each fetches one and gets the other in a single swap.
    vec3 middleTap = rawAt(ivec2(middle.x, first.x ? edge.y : middle.y));
    vec3 otherTap = middleTap + (first.x ? 1. : -1.)*dFdxFine(middleTap);
    Row outer = Row(rawAt(edge),rawAt(ivec2(own.x,edge.y)),first.x ? middleTap : otherTap);
    Row centre = Row(rawAt(ivec2(edge.x,middle.y)),rawAt(ivec2(own.x,middle.y)),first.x ? otherTap : middleTap);
    Row here = Row(rawAt(ivec2(edge.x,own.y)),rawAt(own),rawAt(ivec2(middle.x,own.y)));
    vec3 diagonal = rawAt(far);

    float side = first.y ? 1. : -1.;
    Row peer = Row(here.edge + side*dFdyFine(here.edge),
                   here.own + side*dFdyFine(here.own),
                   here.middle + side*dFdyFine(here.middle));
    Row values = Row(across(outer,wx,first.x),across(here,wx,first.x),across(centre,wx,first.x));
    vec3 result = combine(values,combine(peer,diagonal,wx,first.x),wy,first.y);

    // At very small shifts, rounding near a power of two can move
    // just one footprint to the next source pixel. Also check quad
    // parity. Use the general path when an exchange was not valid.
    vec2 alignedBase = vec2(base-lane);
    vec2 delta = vec2(dFdxFine(alignedBase.x),dFdyFine(alignedBase.y));
    aligned = all(equal(delta,vec2(0.)));
    vec3 lo = min(min(here.own,here.middle),min(centre.own,centre.middle));
    vec3 hi = max(max(here.own,here.middle),max(centre.own,centre.middle));
    return clamp(result,min(lo,vec3(1.)),max(hi,vec3(0.)));
}

void main() {
    if (source == destination && pc.colorShift.x != 0u) {
        bool aligned;
        vec3 color = nativeAt(gl_FragCoord.xy - vec2(origin), aligned);
        if (aligned) {
            outColor = vec4(color,1.);
            return;
        }
    }
    if (source != destination || pc.colorShift.x != 0u) {
        outColor = vec4(resample(gl_FragCoord.xy - vec2(origin)),1.);
        return;
    }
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
