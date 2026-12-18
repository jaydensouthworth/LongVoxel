//! Replay just the visibility decisions on one real lighting queue.
//! Retain the renderer's sampling code, using scratch outputs and no
//! mutations to the cache, requests, or scene.
use super::gpu::{Bench, Case, Pass};
use anyhow::{ensure, Context, Result};

fn shader() -> Result<String> {
    let light = include_str!("../../shaders/light.comp");
    let section = |start: &str, end: &str| -> Result<&str> {
        let i = light
            .find(start)
            .with_context(|| format!("light.comp changed at {start}"))?;
        let j = light[i..]
            .find(end)
            .with_context(|| format!("light.comp changed at {end}"))?;
        Ok(&light[i..i + j])
    };
    let includes = section("#version", "vec3 emissionInTree")?;
    let request = section("LightReq r = reqs[i];", "if (usesLocalIrradiance()")?;
    let setup = section("vec3 org = receiverAt", "if (!indirectOnly) {")?;
    let sky = section("vec2 pair = vec2(rand01(rng)", "bool blocked = false;")?;
    // This replay covers a single near tree with hard, opaque materials.
    let sun_cap = section("float capN = sd.y", "sunVis = traceOcc(0u, S, org, sd")?;
    let sun_ray = section(
        "sunVis = traceOcc(0u, S, org, sd",
        "if (sunVis > 0.0 && farOn)",
    )?;
    let sky_ray = section("float skyVis = blocked", "// an inherited value")?;
    let source = format!(
        r#"{includes}
layout(set=1,binding=2,std430) readonly buffer Projections {{ uint depth[]; }};
layout(set=1,binding=3,std430) writeonly buffer Answers {{ uint answer[]; }};
#define PACKED
#include "projection.glsl"
#ifdef HYBRID
#include "witness.glsl"
#endif
void main() {{
    uint i = gl_GlobalInvocationID.x;
    #ifdef CANOPY_PROBE
    if (i==0u) {{
        vec3 p=vec3(120.50922,95.99986,243.5);
        vec3 d=vec3(0.41186208,0.40287414,0.81735057);
        uint visible=uint(all(lessThanEqual(liveExits(p),ivec3(p))));
        answer[0]=visible;
        answer[1]=certify(p,d,0.00034087346,0.021,1.);
        answer[2]=uint(traceOcc(0u,256.,p+vec3(pc.nearRoot.xyz),d,0.021,0.,0.00034087346,1.,true));
    }}
    return;
    #endif
    uint count = min(reqLastTotal, uint(pc.light.y));
    if(i==0u) answer[0]=count;
    if(i>=count) return;
    {request}
    {setup}
    #if defined(CENTRE) || defined(HARD) || defined(MAP)
    sd=sunD;
    #endif
    #if defined(HARD) || defined(MAP)
    kSun=0.;
    fl=1.;
    #endif
    float tNear=1e30;
    {sun_cap}
    #ifdef INSPECT
    for(uint k=0;k<3;k++){{
        answer[7*i+k+1]=floatBitsToUint(org[k]-float(pc.nearRoot[k]));
        answer[7*i+k+4]=floatBitsToUint(sd[k]);
    }}
    answer[7*i+7]=floatBitsToUint(capN);
    return;
    #endif
    uint proof=0u;
    #if defined(HYBRID)
    proof=certify(org-vec3(pc.nearRoot.xyz),sd,capN,kSun,fl);
    if(proof!=0u) sunVis=float(proof==2u);
    else
    #endif
    #if defined(MAP)
    // Receivers outside the indexed page use traversal.
    vec3 q=org-vec3(pc.nearRoot.xyz);
    if(all(greaterThanEqual(q,vec3(0.))) && all(lessThan(q,vec3(N))))
        sunVis=float(all(lessThanEqual(liveExits(q),ivec3(q))));
    else
    #endif
    #ifndef OMIT_SUN
    {{ {sun_ray} }}
    #endif
    float savedSun=sunVis;
    bool blocked=false;
    // Restore the usual footprint for sky in the hard-shadow variants.
    fl=perFace ? 1. : max(0.5*s,1.);
    {sky}
    #ifndef OMIT_SKY
    {sky_ray}
    #else
    float skyVis=0.;
    #endif
    answer[1u+i]=uint(savedSun) | (uint(skyVis)<<1) | (proof<<2);
}}
"#
    );
    ensure!(
        !source.contains("LC_X(")
            && !source.contains("LC_Y(")
            && sun_ray.matches("traceOcc(").count() == 1
            && sky_ray.matches("traceOcc(").count() == 1,
        "light.comp replay needs review"
    );
    Ok(source)
}

#[test]
fn visibility_replay_tracks_light_shader() -> Result<()> {
    shader().map(drop)
}

pub fn run(b: &mut Bench, name: &str, rounds: usize) -> Result<()> {
    let src = shader()?;
    if name == "canopy" {
        // Rounding the real y to Q10 would move this receiver to the
        // far side of the canopy slab. Require blocked or fallback.
        let probe = [Pass {
            pipeline: b.compile(&src, &["HYBRID", "CANOPY_PROBE"])?,
            groups: 1,
            args: [0; 4],
        }];
        let answer = b.read(&Case::new("probe", &probe), 3)?;
        ensure!(
            answer[0] == 0 && answer[1] < 2 && answer[2] == 0,
            "subvoxel canopy ray {answer:?}"
        );
    }
    let modes = [
        ("disc+sky", "DISC"),
        ("sky", "OMIT_SUN"),
        ("disc", "OMIT_SKY"),
        ("centre+sky", "CENTRE"),
        ("hard+sky", "HARD"),
        ("map+sky", "MAP"),
        ("hybrid+sky", "HYBRID"),
    ];
    let mut passes = Vec::new();
    for (_, mode) in modes {
        passes.push([Pass {
            pipeline: b.compile(&src, &[mode])?,
            groups: (1 << 19) / 64,
            args: [0; 4],
        }]);
    }
    let cases: Vec<_> = modes
        .iter()
        .zip(&passes)
        .map(|((tag, _), p)| Case::new(tag, p))
        .collect();
    let n = b.read(&cases[0], 1)?[0] as usize;
    ensure!(
        (1..=1 << 19).contains(&n),
        "{name} no usable lighting requests ({n})"
    );
    let mut outputs = Vec::new();
    for case in &cases {
        outputs.push(b.read(case, n + 1)?);
    }
    let mut changed = [0; 4];
    let mut proof = [0; 3];
    for i in 1..=n {
        let results = std::array::from_fn(|k| outputs[k][i]);
        let [both, sky, sun, centre, hard, map, hybrid] = results;
        if hybrid & 3 != both || hybrid >> 2 > 2 {
            let inspect = [Pass {
                pipeline: b.compile(&src, &["INSPECT"])?,
                ..passes[0][0]
            }];
            let values = b.read(&Case::new("inspect", &inspect), 1 + 7 * i)?;
            let ray: &[f32] = bytemuck::cast_slice(&values[1 + 7 * (i - 1)..]);
            anyhow::bail!("{name} incorrect witness on request {i}: {results:?} for {ray:?}");
        }
        proof[(hybrid >> 2) as usize] += 1;
        ensure!(
            both == sky | sun
                && sky & 1 == 0
                && sun & 2 == 0
                && [centre, hard, map].iter().all(|v| v & 2 == sky),
            "{name} inconsistent replay {i} {results:?}"
        );
        for (k, diff) in [both ^ centre, centre ^ hard, hard ^ map, both ^ map]
            .into_iter()
            .enumerate()
        {
            changed[k] += diff;
        }
    }
    println!(
        "{name} queue={n} disc_to_centre={} centre_to_hard={} hard_to_map={} disc_to_map={}",
        changed[0], changed[1], changed[2], changed[3]
    );
    let fallback_groups = outputs[6][1..]
        .chunks(32)
        .filter(|lanes| lanes.iter().any(|v| v >> 2 == 0))
        .count();
    println!(
        "{name} hybrid fallback={} blocked={} clear={} fallback_groups={}/{}",
        proof[0],
        proof[1],
        proof[2],
        fallback_groups,
        n.div_ceil(32)
    );
    let times = b.measure(&format!("{name} replay"), &cases, rounds)?;
    println!(
        "{name} replay sun_removed={:.5}ms map_saving={:.5}ms hybrid_saving={:.5}ms",
        times[0] - times[1],
        times[0] - times[5],
        times[0] - times[6]
    );
    Ok(())
}
