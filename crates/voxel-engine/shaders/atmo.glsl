// Analytic atmosphere: Rayleigh air plus a haze layer, single scattering
// with a closed-form path integral. The sky and the aerial perspective on
// terrain are the same function evaluated over different path lengths, so
// distant ranges fade into exactly the sky colour behind them.
// Mirrors atmosphere.rs (which integrates it for the ambient terms).
// Requires frame.glsl.

const vec3 BETA_R = vec3(5.8e-6, 13.5e-6, 33.1e-6); // Rayleigh at sea level, 1/m
const float H_R = 8000.0;                           // Rayleigh scale height, m
const float HAZE_REF_ALT = 800.0;                   // altitude the haze density refers to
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

// In-scattered sun light per unit of extinction along view direction d,
// from camera altitude `alt`.
vec3 atmoSource(vec3 d, float alt, out vec3 betaR, out float betaM) {
    float rhoR = exp(-alt / H_R);
    float rhoM = exp(-(alt - HAZE_REF_ALT) / pc.atmo.y);
    betaR = BETA_R * rhoR;
    betaM = pc.atmo.x * rhoM;
    float mu = dot(d, pc.sun.xyz);
    float pR = 0.0596831 * (1.0 + mu * mu);
    const float g = 0.76;
    float pM = 0.0795775 * (1.0 - g * g) / pow(1.0 + g * g - 2.0 * g * mu, 1.5);
    // sun light reaching the scattering point (attenuated along the sun path)
    vec3 tauSun = (BETA_R * H_R * rhoR + pc.atmo.x * pc.atmo.y * rhoM)
        * airMass(pc.sun.y);
    vec3 eSun = pc.atmo.z * exp(-tauSun);
    vec3 s = eSun * (betaR * pR + vec3(betaM * pM)) / (betaR + vec3(betaM));
    // multiple scattering: a soft, slightly desaturated lift
    float ms = dot(s, vec3(0.2126, 0.7152, 0.0722));
    return s * 1.15 + vec3(ms) * 0.35;
}

// Radiance of the open sky in direction d (times pi, the engine's unit).
vec3 skyRadiance(vec3 d) {
    // (how high the eye is over the world's datum: not its height in the
    // tree's window, which is a shift cell more or less when the window
    // has moved up or down)
    float alt = pc.pos.w;
    vec3 betaR;
    float betaM;
    vec3 src = atmoSource(d, alt, betaR, betaM);
    float m = airMass(d.y);
    vec3 tau = betaR * H_R * m + vec3(betaM * pc.atmo.y * m);
    vec3 col = src * (1.0 - exp(-tau)) * PI;
    // below the horizon: fade to a dim ground haze
    float below = clamp(-d.y * 6.0, 0.0, 1.0);
    col = mix(col, col * vec3(0.55, 0.57, 0.60), below);
    // sun disc with a tight aureole
    float mu = dot(d, pc.sun.xyz);
    float disc = smoothstep(cos(pc.sun.w * 1.6), cos(pc.sun.w), mu);
    col += pc.sunColor.rgb * (disc * 60.0 + pow(max(mu, 0.0), 900.0) * 1.5);
    return col;
}

// Fade a surface colour (radiance * pi) seen at distance `len` meters
// along direction d: extinction plus in-scattering over the actual path.
vec3 aerialPerspective(vec3 col, vec3 d, float len) {
    float alt = pc.pos.w;
    vec3 betaR;
    float betaM;
    vec3 src = atmoSource(d, alt, betaR, betaM);
    float rhoR = exp(-alt / H_R);
    float rhoM = exp(-(alt - HAZE_REF_ALT) / pc.atmo.y);
    vec3 tau = BETA_R * pathDensity(rhoR, d.y, H_R, len)
        + vec3(pc.atmo.x * pathDensity(rhoM, d.y, pc.atmo.y, len));
    vec3 trans = exp(-tau);
    return col * trans + src * (1.0 - trans) * PI;
}

// Sky irradiance on a surface with normal n (precomputed lobes).
vec3 skyAmbient(vec3 n) {
    return n.y >= 0.0 ? mix(pc.ambSide.rgb, pc.ambUp.rgb, n.y)
                      : mix(pc.ambSide.rgb, pc.ambDown.rgb, -n.y);
}

vec3 tonemap(vec3 col) {
    col *= pc.sunColor.w;
    // ACES-fit filmic curve
    col = clamp((col * (2.51 * col + 0.03)) / (col * (2.43 * col + 0.59) + 0.14),
                0.0, 1.0);
    return pow(col, vec3(1.0 / 2.2));
}
