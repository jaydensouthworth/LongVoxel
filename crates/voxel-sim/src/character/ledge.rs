//! Survey a step beyond the automatic walking limit. Keep geometry and
//! the collision path independent of a game's traversal animations.
use super::*;

/// Distances from the starting feet along the horizontal approach.
/// The lip, upper contact plane, and landing are all in world metres.
#[derive(Clone, Copy, Debug)]
pub struct Ledge {
    pub feet: DVec3,
    pub forward: DVec3,
    pub rise: f64,
    pub edge: f64,
    pub distance: f64,
    /// How far the whole body fits before it must lift.
    pub approach: f64,
}

impl Ledge {
    pub fn lip(self) -> DVec3 {
        self.feet + self.forward * self.edge + DVec3::Y * self.rise
    }

    pub fn landing(self) -> DVec3 {
        self.feet + self.forward * self.distance + DVec3::Y * self.rise
    }

    /// Advance the collision body to the next sample of a traversal.
    /// Lift, then move forward, even on a frame spanning the corner.
    /// A moved obstacle interrupts the action without committing a
    /// partial sweep. Losing the landing leaves the body in free fall.
    pub fn transfer(
        self,
        world:&mut WorldVoxels,
        body:&mut Character,
        travel:f64,
        lift:f64,
    ) -> Result<bool> {
        ensure!(travel.is_finite() && lift.is_finite(), "invalid ledge position");
        let from=body.centre_m;
        let next=self.position(travel,lift)+DVec3::Y*body.half_m.y;
        let pivot=from.with_y(next.y);
        for (a,b) in [(from,pivot),(pivot,next)] {
            if a!=b && sweep_box(world,a,body.half_m,b-a)?
                .is_some_and(|h|h.inside || h.fraction<1.-1e-8) {
                body.grounded=false;
                return Ok(false)
            }
        }
        let done=travel>=self.distance && lift>=self.rise;
        let supported=done && seated(world,next,body.half_m)?;
        body.centre_m=next;
        body.grounded=supported;
        body.vertical_speed=0.;
        body.aside=None;
        Ok(!done || supported)
    }

    /// Project a requested translation onto the surveyed free space.
    /// A continuous trajectory arriving at the edge must finish the
    /// lift before moving the full standing box over the lip.
    pub fn position(self, travel: f64, lift: f64) -> DVec3 {
        let upper = lift >= self.rise;
        self.feet
            + self.forward * travel.clamp(0., if upper { self.distance } else { self.approach })
            + DVec3::Y * lift.clamp(0., self.rise)
    }
}

fn seated(world:&mut WorldVoxels,p:DVec3,half:DVec3)->Result<bool>{
    Ok(sweep_box(world,p,half,DVec3::NEG_Y*(f64::from(VOXEL_M)*0.25))?
        .is_some_and(|h| !h.inside && h.fraction<0.001))
}

impl Character {
    /// Find a ledge in reach, from a grounded start. Probe the face at
    /// the middle of the body, then verify support for *both* sides at
    /// the lip and at the landing. A broad sweep alone would also find
    /// a bannister beside a stair, a post or an overhanging branch.
    pub fn ledge(
        &self,
        world: &mut WorldVoxels,
        direction: DVec2,
        reach: f64,
        highest: f64,
        inset: f64,
    ) -> Result<Option<Ledge>> {
        ensure!(reach.is_finite() && highest.is_finite() && inset.is_finite() &&
            reach > 0. && inset >= 0., "invalid ledge survey");
        let Some(direction) = direction.try_normalize() else { return Ok(None) };
        let unit = f64::from(VOXEL_M);
        let min = self.max_step_m + 0.5 * unit;
        if !self.grounded || highest <= min { return Ok(None) }
        let feet = self.centre_m - DVec3::Y*self.half_m.y;
        let forward = DVec3::new(direction.x, 0., direction.y);
        let lateral = DVec3::new(-direction.y, 0., direction.x);
        let radius = self.half_m.x.min(self.half_m.z);
        let thick = (unit * 0.45).min(radius);
        let probe = DVec3::new(thick,(highest-min)*0.5,thick);
        let origin = feet + DVec3::Y*((min+highest)*0.5);
        let Some(hit) = sweep_box(world,origin,probe,forward*reach)? else { return Ok(None) };
        if hit.inside {return Ok(None)}
        // Find the bearing of the whole lip, not the normal of the
        // first voxel face. On oblique approaches both hands should
        // arrive together. Survey again along this direction. The
        // outer samples may lie a little beyond the original reach.
        let face_distance=|side:f64,world:&mut WorldVoxels| -> Result<Option<f64>> {
            let limit=reach+radius*1.3;
            let at=origin+lateral*(side*radius);
            Ok(sweep_box(world,at,probe,forward*limit)?.filter(|h| !h.inside)
               .map(|h|h.fraction*limit))
        };
        let mut aligned=forward;
        if let (Some(a),Some(b))=(face_distance(-0.8,world)?,face_distance(0.8,world)?) {
            let slope=(b-a)/(1.6*radius);
            if (0.035..1.22).contains(&slope.abs()) && ((a+b)*0.5-hit.fraction*reach).abs()<unit*1.5 {
                aligned=(forward-lateral*slope).normalize();
            }
        }
        let forward=aligned;
        let lateral=DVec3::new(-forward.z,0.,forward.x);
        let Some(hit)=sweep_box(world,origin,probe,forward*reach)? else{return Ok(None)};
        if hit.inside {return Ok(None)}
        // Back out the small horizontal extent of the ray on the hit
        // face. Never divide by a grazing component at a voxel corner.
        let across = forward.abs().dot(self.half_m);
        let front = if hit.normal[0] != 0 {forward.x.abs()} else {forward.z.abs()};
        let edge = hit.fraction*reach + thick / front.max(0.5);
        if edge > reach {return Ok(None)}
        let distance = edge + across + inset;
        let mut surface = f64::NEG_INFINITY;
        let mut lowest = f64::INFINITY;
        let start = highest + unit;
        let drop = start - min;
        // Sampling slightly behind the lip allows a worn or rounded
        // edge. An unsupported landing, a run of risers or a single
        // point standing above the whole tread cannot pass.
        for along in [edge+unit*1.5, distance, distance+radius*0.76] {
            for side in [-0.72,0.,0.72] {
                let p = feet + forward*along + lateral*(side*radius) + DVec3::Y*(start+thick);
                let Some(top) = sweep_box(world,p,DVec3::splat(thick),DVec3::NEG_Y*drop)?
                    else {return Ok(None)};
                if top.inside {return Ok(None)}
                let height=start-top.fraction*drop;
                surface = surface.max(height);
                lowest = lowest.min(height);
                if surface-lowest > unit*1.01 || surface > highest+1e-8 {
                    return Ok(None)
                }
            }
        }
        // Snap back to the exact upper voxel face, including in negative
        // coordinates where an ulp of overlap can block a lateral sweep.
        let rise = ((feet.y+surface)/unit).round()*unit-feet.y;
        let lift = DVec3::Y*rise;
        let travel = forward*distance;
        let approach = sweep_box(world,self.centre_m,self.half_m,travel)?
            .map_or(0.,|a|a.fraction*distance).min(edge);
        let near = self.centre_m + forward*approach;
        for (from, motion) in [
            (self.centre_m,lift), (near,lift),
            (self.centre_m+lift,travel),
        ] {
            if sweep_box(world,from,self.half_m,motion)?.is_some_and(|h|h.inside || h.fraction<1.) {
                return Ok(None)
            }
        }
        // Support must reach the final footprint, not stop one voxel
        // below the highest sample on the approach.
        let landing = self.centre_m+lift+travel;
        if !seated(world,landing,self.half_m)? {
            return Ok(None)
        }
        Ok(Some(Ledge{feet,forward,rise,edge,distance,approach}))
    }
}
