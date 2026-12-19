// Material coordinates live in the rigid part. The finish follows a hand
// through a moving pose, including at a seam between two oriented cells.
layout(location=8) in vec3 localPoint;
layout(location=9) in vec2 cornerUV;
layout(location=12) in vec3 centrePoint;

layout(set=1,binding=11) uniform sampler3D fibres;

// Keep interpolation in lattice space so every octave has the same
// continuous slope, including where the 32-cube wraps. Explicit level
// zero also makes this usable inside divergent material branches.
vec4 grainField(vec3 p) {
    vec3 t = fract(p);
    vec3 at = floor(p) + t*t*(3.-2.*t) + 0.5;
    return textureLod(fibres,at/32.,0.)*2.-1.;
}

float tooth(vec3 p) {
    return grainField(p).x;
}

struct Grain {
    vec3 roll;
    float footprint;
    vec3 along;
    vec3 across;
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
    vec2 size = max(vec2(dot(u,u),dot(v,v)),vec2(1.e-28));
    vec2 inv = inversesqrt(size) * sign(ux.x*uy.y-ux.y*uy.x);
    vec3 roll = u*(weight.x*inv.x)+v*(weight.y*inv.y);

    // Tangents have the same scale factor (the UV determinant), so
    // the longer edge of a face stays the longer edge as it turns.
    // Use the original part coordinates for the fibre direction and
    // the posed cross-grain for the small changes of surface normal.
    // Taper the directional terms to zero on nearly square facets.
    bool horizontal = size.x>size.y;
    vec3 along = horizontal ? (dx*uy.y-dy*ux.y)*inv.x : (dy*ux.x-dx*uy.x)*inv.y;
    vec3 across = horizontal ? v*inv.y : u*inv.x;
    float elongated = 1.-smoothstep(0.23,0.79,min(size.x,size.y)/max(size.x,size.y));
    return Grain(roll,diameter,along*elongated,across*elongated);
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


// Surface finishes for rigid articles. Their fields are larger than
// those on a face or sleeve. Keep the colour of the wide bands after
// the relief of individual fibres has become too fine to resolve.
// Always evaluate at a point on the part, never the world or screen.
void workedFinish(uint kind, Grain g, uint variant, float occlusion,
                  inout vec3 normal, inout MaterialDef m) {
    float visible = 1.-smoothstep(0.009,0.024,g.footprint);
    if (visible<=0.) return;
    uint h = variant*0x85ebca6bu;
    vec3 seed = vec3(uvec3(h,h>>8u,h>>16u)&255u)*(1./19.);
    vec3 p = localPoint;
    float wash = tooth(p*6.2+seed);
    float edge = min(1.,dot(g.roll,g.roll)*1.45);
    float detail = 1.-smoothstep(0.003,0.010,g.footprint);
    float fine = 1.-smoothstep(0.001,0.0042,g.footprint);
    float relief, change;
    if (kind==1u) {
        // Long, slightly wandering cuts on rails, spokes and planks.
        // Resolve the narrow dark fibres only when their width permits.
        vec3 q = p - 0.89 * dot(p,g.along)*g.along;
        vec3 cut = q*28. + seed + 0.49*wash;
        float streak = tooth(cut);
        float pore = detail*tooth(cut*2.51+streak*0.71);
        float line = fine*tooth(cut*5.7+streak);
        change = 0.17*wash + 0.26*streak + 0.24*pore + 0.16*line + 0.21*edge;
        relief = 0.039*pore + 0.031*line;
        m.roughness += visible*(0.058*streak-0.097*edge);
    } else if (kind==2u) {
        // Fading in a bolt of linen, then the rougher tufts of fibre.
        float thread = detail*tooth(p*44.-seed);
        float lint = fine*tooth(p*141.+wash);
        change = 0.19*wash + 0.19*thread + 0.21*lint;
        relief = 0.021*lint;
    } else {
        // The raised edges of the metal wear brighter and smoother.
        // Darker, rougher oxide survives at the base of each fitting.
        float hammer = tooth(p*24.-seed);
        float pits = detail*tooth(p*71.+seed);
        float worn = edge - occlusion;
        change = 0.128*wash + 0.098*hammer + 0.155*pits + 0.21*worn;
        relief = 0.041*hammer + 0.029*pits;
        m.roughness += visible*(0.059*hammer - 0.16*worn);
    }
    m.roughness = clamp(m.roughness,0.32,1.);
    m.albedo *= 1.+visible*change;
    normal = normalize(normal + visible*(relief*g.across + (kind==2u ? 0. : 0.29)*g.roll));
}
