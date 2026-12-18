// Material coordinates live in the rigid part. The finish follows a hand
// through a moving pose, including at a seam between two oriented cells.
layout(location=8) in vec3 localPoint;
layout(location=9) in vec2 cornerUV;
layout(location=12) in vec3 centrePoint;

vec4 fibre(uvec4 h) {
    h ^= h>>16u;
    h *= 0x7feb352du;
    h ^= h>>15u;
    h *= 0x846ca68bu;
    return vec4(h)*(2./4294967296.)-1.;
}

float tooth(vec3 p) {
    uvec3 d = uvec3(0x692d484du,0x9e3779b9u,0xb5297a4du);
    uvec3 a = uvec3(ivec3(floor(p))) * d;
    uvec4 h = (a.x+a.y+a.z) + uvec4(0,d.x,d.y,d.x+d.y);
    vec3 t = fract(p);
    t = t*t*(3.-2.*t);
    vec4 q = mix(fibre(h),fibre(h+d.z),t.z);
    vec2 x = mix(q.xz,q.yw,t.x);
    return mix(x.x,x.y,t.y);
}

struct Grain {
    vec3 roll;
    float footprint;
};

Grain footprint(vec3 relative) {
    vec2 ux = dFdx(cornerUV);
    vec2 uy = dFdy(cornerUV);
    // Match all three derivatives at the pixel centre. The centroid
    // used for shading can jump between sample positions at an edge.
    vec3 x = dFdx(centrePoint), y = dFdy(centrePoint);
    vec3 dx = dFdx(localPoint), dy = dFdy(localPoint);
    float diameter = sqrt(max(dot(dx,dx),dot(dy,dy)));

    // Integrate a narrow eased edge over the pixel. Resolve the two
    // tangents on the actual surface, including oblique and deformed
    // cells. Suppress the roll when opposite edges share a pixel.
    vec2 width = inversesqrt(max(ux*ux + uy*uy,vec2(1.e-15)));
    float pixel = 2.*pc.params.x*dot(relative,pc.forward.xyz)/cp.target.y;
    float radius = min(0.00132/max(pixel,1.e-5),6.);
    vec2 side = cornerUV - 0.5;
    vec2 dist = (0.5-abs(side))*width;
    vec2 weight = sign(side) * smoothstep(vec2(3.),vec2(10.),width)
                * clamp(radius+0.5-dist,0.,min(radius,1.));
    vec3 u = x*uy.y - y*ux.y;
    vec3 v = y*ux.x - x*uy.x;
    weight *= inversesqrt(max(vec2(dot(u,u),dot(v,v)),vec2(1.e-28)));
    return Grain((weight.x*u+weight.y*v)*sign(ux.x*uy.y-ux.y*uy.x),diameter);
}

// A broad stain, smaller flecks and the collected dirt in a fold.
// The seed belongs to the variant, never the transient instance slot.
// Filter each band independently and converge to the impostor's mean.
//
// All of it is gone by the time a pixel is 11 mm across. A figure stops
// being drawn with this finish where a pixel is about as wide as a cell
// of its model (16 mm), and until 2026-12-16 the stains held to 52 mm:
// across a market square the nearer half of the crowd was mottled and
// the farther half plain, each figure changing as it crossed the line,
// and flecks a centimetre across, sampled once a pixel, were a scatter
// of pale dots on every gown.
float weatheredMix(Grain g, float mean, float occlusion, uint variant) {
    float fade = 1.-smoothstep(0.004,0.011,g.footprint);
    if (fade<=0.) return mean;
    uint h = variant * 0x9e3779b9u;
    vec3 seed = vec3(uvec3(h,h>>8u,h>>16u)&255u) * (1./13.);
    // Quantise the finest flecks towards the grain of the carved
    // surface. A wider, low-contrast wash stays visible farther away.
    vec3 p = localPoint * vec3(14.,9.,14.);
    float washing = tooth(p+seed);
    float mark = washing * 0.29 + occlusion * 0.33;
    if (g.footprint<0.006) {
        float detail = 1.-smoothstep(0.002,0.006,g.footprint);
        vec3 fleck = p*vec3(14.,21.,14.);
        fleck += (0.5-fract(fleck))*detail*0.72;
        float splash = tooth(fleck*vec3(0.29,0.31,0.29)-seed);
        mark += (splash * 0.20 + smoothstep(0.38,0.87,splash+0.23*washing)*0.28-0.035)*detail;
    }
    float width = 4.*mean*(1.-mean);
    float coverage = clamp(mean+width*mark,0.,1.);
    return mix(mean,coverage,fade);
}

void finishEdge(Grain g, inout vec3 n, inout vec3 albedo, float rough, float wrap, bool matte) {
    // A broad, diffuse response also softens submillimetre edges.
    // Otherwise the control cells show through continuous planes.
    float soft = smoothstep(0.09,0.30,wrap);
    float edge = mix(matte ? 0.12 : 0.46,0.052,soft);
    n = normalize(n+g.roll*edge);
    float wear = min(1., dot(g.roll,g.roll)) * (1.-soft);
    if (!matte) albedo += wear * (albedo * 0.14 + vec3(0.013) * rough);
    if (g.footprint<0.006) {
        float nap = tooth(localPoint*164.)*(1.-smoothstep(0.0018,0.006,g.footprint));
        if (g.footprint<0.002) {
            nap += tooth(localPoint*641.)*(1.-smoothstep(0.00062,0.002,g.footprint))*1.55;
        }
        albedo *= 1.+nap*(0.025+0.073*rough);
    }
}
