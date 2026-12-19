// Analytic atmosphere: Rayleigh air plus a haze layer, single scattering
// with a closed-form path integral. The sky and the aerial perspective on
// terrain are the same function evaluated over different path lengths, so
// distant ranges fade into exactly the sky colour behind them.
// Mirrors atmosphere.rs (which integrates it for the ambient terms).
// Requires frame.glsl.

const vec3 BETA_R = vec3(5.8e-6, 13.5e-6, 33.1e-6); // Rayleigh at sea level, 1/m
const float H_R = 8000.0;                           // Rayleigh scale height, m
const float PI = 3.14159265;

// Relative air mass toward elevation sine `sy` (1 at the zenith, ~40 at
// the horizon), a fit that stays finite at and below the horizon.
float airMass(float sy) {
    sy = max(sy, 0.0);
    return 1.0 / (sy + 0.025 * exp(-11.0 * sy));
}

// Integral of exp(-y/H) along a segment: start density `rho0`, vertical
// direction component `dy`, length `len` (all meters).
float pathDensity(float rho0, float dy, float H, float len) {
    float x = dy * len / H;
    float k = abs(x) < 1e-3 ? 1.0 - 0.5 * x : (1.0 - exp(-x)) / x;
    return rho0 * len * k;
}

// Phase functions weighted by the two optical paths. Aerosols drop
// out much sooner than air on an upward ray. The mean optical depth
// supplies an isotropic second scattering term even opposite the sun.
vec3 atmoSource(vec3 d, vec3 ray, float mist) {
    float mu = dot(d, pc.sun.xyz);
    float pR = 0.0596831 * (1.0 + mu * mu);
    const float g = 0.76;
    float pM = 0.0795775 * (1.0 - g * g) / pow(1.0 + g * g - 2.0 * g * mu, 1.5);
    vec3 phase = (ray * pR + vec3(mist * pM)) / max(ray + vec3(mist), vec3(1e-25));
    return pc.sunColor.rgb * (phase + vec3(pc.ambDown.w));
}

// Fixed world directions, with no pole, face seam or camera translation.
// Each star is supported strictly inside its cell on a sphere in a 3D
// lattice. The jittered primary and reflection rays see the same catalogue.
vec3 starLayer(vec3 p, uint seed, float radius) {
    uvec3 i = uvec3(ivec3(floor(p)));
    uint h = (i.x * 0x9e3779b9u + i.y * 0x1f123bb5u + i.z * 0x846ca68bu) ^ seed;
    h = (h ^ (h >> 16u)) * 0x7feb352du;
    h = (h ^ (h >> 15u)) * 0x846ca68bu;
    h ^= h >> 16u;
    vec3 c = vec3((uvec3(h) >> uvec3(0u, 8u, 16u)) & 255u) / 255.0;
    vec3 delta = fract(p) - (radius + (1.0 - 2.0 * radius) * c);
    float r2 = dot(delta, delta) / (radius * radius);
    float power = max(1.0 - r2, 0.0);
    float light = float(h >> 24u) / 255.0;
    vec3 tint = mix(vec3(0.45, 0.69, 1.0), vec3(1.0, 0.76, 0.46), c.x);
    return tint * (power * power * (0.08 + 2.6 * pow(light, 9.0)));
}

float starCloud(vec3 p) {
    ivec3 i = ivec3(floor(p));
    vec3 t = smoothstep(0.0, 1.0, fract(p));
    uint h = uint(i.x)*0x8da6b343u + uint(i.y)*0xd8163841u + uint(i.z)*0xcb1ab31fu;
    uvec4 row = h + uvec4(0u,0x8da6b343u,0xd8163841u,0x65bceb84u);
    uvec4 next = row + 0xcb1ab31fu;
    row = (row ^ (row>>16u)) * 0x7feb352du;
    next = (next ^ (next>>16u)) * 0x7feb352du;
    vec4 z = mix(vec4(row>>16u), vec4(next>>16u), t.z);
    vec2 y = mix(z.xy, z.zw, t.y);
    return mix(y.x,y.y,t.x) * (1.0 / 65536.0);
}

vec3 spaceSky(vec3 d) {
    if (pc.backdrop.w == 0.0) return pc.backdrop.rgb;
    uint seed = floatBitsToUint(pc.ambSide.w);
    // Rotate the two catalogues independently so their lattices do
    // not line up with the world axes or with one another.
    vec3 p = d;
    p.xy = mat2(0.6,0.8,-0.8,0.6) * p.xy;
    p.yz = mat2(0.8,0.6,-0.6,0.8) * p.yz;
    vec3 stars = starLayer(p * 141.0, seed, 0.114)
        + starLayer(p.zxy * 63.0 + p * 13.0, seed ^ 0xc75f4bafu, 0.105) * 1.55;
    vec3 at = d + vec3(float(seed & 255u) / 255.0);
    float clouds = 0.51 * starCloud(at * 8.0) + 0.28 * starCloud(at * 19.0)
        + 0.14 * starCloud(at * 51.0) + 0.07 * starCloud(at * 129.0);
    float band = abs(dot(d, vec3(0.34, 0.909, -0.242)) + (clouds-0.5)*0.19);
    float lobe = exp(-abs(band - 0.04)*13.0) * clouds*clouds;
    vec3 gas = mix(vec3(0.091,0.018,0.056), vec3(0.013,0.061,0.136), smoothstep(0.0,1.0,clouds));
    stars += lobe * gas;
    float mu = max(0.0, dot(d, pc.sun.xyz));
    float disc = smoothstep(cos(pc.sun.w * 1.6), cos(pc.sun.w), mu);
    return pc.backdrop.rgb + stars * pc.backdrop.w
        + pc.sunColor.rgb * (disc * 60.0 + pow(mu, 1500.0) * 0.32);
}

// Streaks of high ice cloud. Project the ray onto a gently curved
// sheet so the pattern compresses towards the horizon without a pole.
// The phase includes the absolute XZ eye position and wind displacement.
// One sample per direction, shared by the sky and its reflection.
float skyNoise(vec2 p) {
    ivec2 i = ivec2(floor(p));
    vec2 uv = smoothstep(0.0, 1.0, fract(p));
    uint first = uint(i.x) * 0x8da6b343u + uint(i.y) * 0xd8163841u;
    uvec4 h = first + uvec4(0u, 0x8da6b343u, 0xd8163841u, 0x65bceb84u);
    h = (h ^ (h >> 16u)) * 0x7feb352du;
    h = (h ^ (h >> 15u)) * 0x846ca68bu;
    vec2 row = mix(vec2(h.xz >> 16u), vec2(h.yw >> 16u), uv.x);
    return mix(row.x, row.y, uv.y) * (1.0 / 32768.0) - 1.0;
}

vec3 highCloud(vec3 sky, vec3 d, float mu) {
    float level = 1.0 + 0.8 * log(max(pc.atmo.x, 1e-6));
    if (level <= 0.0 || d.y <= 0.001) return sky;
    float dist = 2.0 * level / (d.y + sqrt(d.y * d.y + level * 0.00314));
    vec2 p = pc.backdrop.xy + d.xz * dist;
    vec2 q = mat2(0.946, 0.324, -0.324, 0.946) * p;
    // Wind carries bands of ice along q.x. Offset the entire mass
    // first, then let individual tufts fray at smaller scales. Rotate
    // between scales to avoid wind parallel to a lattice axis.
    mat2 r = mat2(0.6, 0.8, -0.8, 0.6);
    float air = skyNoise(0.92 * q);
    float curl = skyNoise(r * q * 2.65);
    vec2 uv = q * vec2(1.63, 2.57) + vec2(0.25 * air, 0.32 * curl);
    float broad = skyNoise(uv);
    vec2 v = r * uv * 2.73;
    float tuft = skyNoise(v + vec2(curl, broad) * 0.41);
    vec2 u = r * v * 2.16;
    float billow = skyNoise(u + vec2(tuft, broad));
    vec2 tail = q * vec2(14.6, 35.0) + vec2(tuft, curl) * 1.2;
    tail.y += broad * 1.91 + tuft * 0.68 + billow * 0.27;
    float fine = skyNoise(tail);
    float fibre = skyNoise(r * tail * 2.73);
    float tuftlet = skyNoise(r * r * tail * 6.23);
    float cover = pc.backdrop.z;
    float w = air * 0.28 + curl * 0.14 + broad * 0.31 + tuft * 0.23 +
              billow * 0.16 + fine * 0.127 + fibre * 0.087 + tuftlet * 0.055;
    float density = smoothstep(0.31 - cover * 0.58, 0.98 - cover * 0.49, w);
    // Distant rays see a longer path through the ice but also more
    // atmosphere below it. The haze absorbs its contrast at the horizon.
    float extinction = pc.atmo.x * 0.084 + pc.atmo.z * pc.atmo.y;
    float visible = exp(-extinction * airMass(d.y)) * smoothstep(0.0, 0.19, level);
    float opacity = visible * density * (0.29 + 0.46 * cover) * smoothstep(0., 0.33, cover);
    float forward = max(0.0, mu);
    vec3 ice = pc.sunColor.rgb * (0.29 + 0.21 * forward + 0.58 * pow(forward, 17.0)
        + 0.093 * billow - 0.107 * density) + pc.ambUp.rgb * 0.85;
    return mix(sky, max(sky * 0.9, ice), opacity);
}

// Integral of the quartic density between -1 and 1.
float bankMass(float u) {
    return u * (1. - u*u * (2./3. - 0.2*u*u));
}

// Clip against both ends of the sight line before integrating. A mirror
// starts another segment at the pane. Neither a change of tree nor a
// shifted camera origin should move the bank or reset its density.
vec3 throughMist(vec3 col, vec3 offset, vec3 d, float len) {
    if (pc.mist[0].w <= 0.) return col;
    vec3 p = (pc.mist[0].xyz + offset) * pc.mist[1].xyz;
    vec3 v = d * pc.mist[1].xyz;
    float unit = inversesqrt(max(dot(v, v), 1.e-24));
    v *= unit;
    float t = -dot(v, p);
    vec3 closest = p + v * t;
    float depth = 1. - dot(closest, closest);
    if (depth <= 0.) return col;
    float halfLength = sqrt(depth) * unit;
    float mid = t * unit;
    if (mid <= -halfLength || mid >= len + halfLength) return col;
    float a = max(-1., -mid / halfLength);
    float b = min(1., (len - mid) / halfLength);
    float mass = (bankMass(b) - bankMass(a)) * depth * depth * halfLength;
    float scatter = 1. - exp(-max(0., mass * pc.mist[0].w));
    float forward = max(dot(d, pc.sun.xyz), 0.);
    // Diffuse light plus a broad forward lobe. Keep the air visible
    // against shadow, below the value of a directly sunlit surface.
    vec3 air = pc.ambSide.rgb * 0.86 + pc.sunColor.rgb * (0.09 + 0.32 * pow(forward, 6.));
    return mix(col, air, scatter);
}

// Radiance of the open sky in direction d (times pi, the engine's unit).
vec3 skyRadiance(vec3 d) {
    if (pc.backdrop.w >= 0.0) return spaceSky(d);
    float m = airMass(d.y);
    vec3 ray = BETA_R * pc.atmo.x;
    float mist = pc.atmo.z * pc.atmo.y;
    // A grazing ray sees the local mixture until it can cross the
    // haze layer within one optical depth. Keep that limit continuous
    // with the view of distant ground.
    float share = smoothstep(0., max(mist, 0.08), d.y);
    vec3 src = atmoSource(d, ray * mix(pc.atmo.y, H_R, share), mist);
    vec3 vertical = ray * H_R + vec3(mist);
    // Estimate incident light halfway up the visible column. The
    // surface sun has crossed the entire column. Bound the correction
    // for an opaque atmosphere, where the lower light may round to zero.
    vec3 lift = min(vec3(4.), vertical * (0.5 * share * airMass(pc.sun.y)));
    vec3 col = src * exp(lift) * (1.0 - exp(-vertical * m)) * PI;
    // Tint the sky and its contribution to diffuse light together
    // (sky_radiance in atmosphere.rs). Leave the solar disc alone.
    col *= mix(vec3(1.), pc.skyTint.rgb, smoothstep(0., 0.24, d.y));
    // below the horizon: fade to a dim ground haze
    float below = clamp(-d.y * 6.0, 0.0, 1.0);
    col = mix(col, col * vec3(0.55, 0.57, 0.60), below);
    // sun disc with a tight aureole
    float mu = dot(d, pc.sun.xyz);
    float disc = smoothstep(cos(pc.sun.w * 1.6), cos(pc.sun.w), mu);
    if (pc.backdrop.z > 0.0) col = highCloud(col, d, mu);
    col += pc.sunColor.rgb * (disc * 60.0 + pow(max(mu, 0.0), 900.0) * 1.5);
    return col;
}

// Fade a surface colour (radiance * pi) seen at distance `len` meters
// along direction d: extinction plus in-scattering over the actual path.
vec3 ambientPath(vec3 col, vec3 d, float len) {
    if (pc.backdrop.w >= 0.0) return col;
    vec3 ray = BETA_R * pathDensity(pc.atmo.x, d.y, H_R, len);
    float mist = pathDensity(pc.atmo.z, d.y, pc.atmo.y, len);
    vec3 src = atmoSource(d, ray, mist);
    vec3 tau = ray + vec3(mist);
    vec3 trans = exp(-tau);
    return col * trans + src * (1.0 - trans) * PI;
}

vec3 aerialPerspective(vec3 col, vec3 d, float len) {
    return throughMist(ambientPath(col, d, len), vec3(0), d, len);
}

// Sky irradiance on a surface with normal n (precomputed lobes).
vec3 skyAmbient(vec3 n) {
    return n.y >= 0.0 ? mix(pc.ambSide.rgb, pc.ambUp.rgb, n.y)
                      : mix(pc.ambSide.rgb, pc.ambDown.rgb, -n.y);
}

// The visibility cache counts open sky as a share of the entire
// cosine-weighted hemisphere. Even outdoors an upright face sees only
// half sky. Its ambSide integral already contains the lower hemisphere.
// Separate that before applying visibility, or an upright shaded face
// loses the sky twice and borrows the ground's colour in its place.
vec3 surfaceAmbient(vec3 n, float sky, bool finished) {
    if (!finished)
        return skyAmbient(n) * sky + pc.ambDown.rgb * (0.55 * (1.-sky));
    vec3 horizon = max(vec3(0.), 2.*pc.ambSide.rgb - pc.ambDown.rgb);
    vec3 upper = mix(horizon, pc.ambUp.rgb, max(0.,n.y));
    // A second diffuse bounce in shade. The local walls scatter a
    // mixture of the ground light and the light incident from above.
    // Derive it from the same atmosphere, including twilight and night.
    vec3 shelter = pc.ambDown.rgb*0.246 + pc.ambUp.rgb*0.107;
    vec3 lower = mix(shelter,pc.ambDown.rgb*0.59,smoothstep(0.,0.5,sky));
    return upper * sky + lower * (1.-sky);
}

vec3 tonemap(vec3 col) {
    col *= pc.sunColor.w;
    // ACES-fit filmic curve
    col = clamp((col * (2.51 * col + 0.03)) / (col * (2.43 * col + 0.59) + 0.14),
                0.0, 1.0);
    return pow(col, vec3(1.0 / 2.2));
}
