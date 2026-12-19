//! A change of base between two different stances. A conventional
//! cross-fade moves both shoes at once. Instead transfer one contact at
//! a time. The incoming clip may keep playing while a supporting foot
//! stays attached to the previous footprint in world space.
use glam::{Quat,Vec3};

/// Model-space, measured on the ground plane with clearance in Y. The
/// caller maps the bearing point back onto its particular shoe or paw.
#[derive(Clone,Copy,Debug)]
pub struct Footprint {
    pub print: Vec3,
    pub rotation: Quat,
}

#[derive(Clone,Copy,Debug)]
pub struct Transfer {
    origin:[Footprint;2],
    first:usize,
    phase:f32,
    rate:f32,
}

fn ramp(t:f32)->f32{
    let t=t.clamp(0.,1.);
    t*t*(3.-2.*t)
}

impl Transfer {
    /// `seconds` is the requested duration of the whole transition.
    pub fn new(origin:[Footprint;2], first:usize, seconds:f32)->Self {
        assert!(seconds.is_finite() && seconds>0. && first<2);
        Self{origin,first,phase:0.,rate:seconds.recip()}
    }

    /// Advance in real time, retaining each contact in world space. As
    /// for FootLock, displacement is in the *new* model frame. Returns
    /// false once both contacts are completely owned by the new clip.
    pub fn advance(&mut self,dt:f32,displacement:Vec3,rotation:Quat)->bool {
        self.phase=(self.phase+dt.max(0.)*self.rate).min(1.);
        if self.phase>=1. {return false;}
        for old in &mut self.origin{
            old.print=rotation*old.print-displacement;
            old.rotation=(rotation*old.rotation).normalize();
        }
        true
    }

    /// Fraction elapsed. Layered animation can yield to new input
    /// during a transfer and still meet the live pose on the last key.
    pub fn phase(&self)->f32{self.phase}

    /// A short overlap eases the load onto the other limb. Step height
    /// goes to zero on a pivot or if the new print is already underneath
    /// the foot. Never add lift to a swing already clearing the ground.
    pub fn sample(&self, side:usize, to:Footprint, clearance:f32)->Footprint {
        let old=self.origin[side];
        let phase=(self.phase-if side==self.first{0.}else{0.477})/0.523;
        if phase>=1. {return to;}
        if phase<=0. {return old;}
        let a=ramp(phase);
        let mut print=old.print.lerp(to.print,a);
        let d=to.print-old.print;
        let needed=0.28*(d.x*d.x+d.z*d.z).sqrt();
        let rise=clearance.min(needed)*ramp(phase/0.233)*ramp((1.-phase)/0.233);
        print.y=print.y.max(rise);
        Footprint{print,rotation:old.rotation.slerp(to.rotation,a)}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changing_support_keeps_the_other_contact_under_a_moving_root(){
        let a=[-1.,1.].map(|s|Footprint{print:Vec3::new(0.,0.,0.12*s),rotation:Quat::IDENTITY});
        for hz in [24,60,165,240] {
            let mut change=Transfer::new(a,1,0.40);
            let delta=Vec3::X/hz as f32;
            let step=Quat::from_rotation_y(1.1/hz as f32);
            let mut position=Vec3::ZERO;
            let mut local=Quat::IDENTITY;
            let mut moving=[false;2];
            for i in 1..hz {
                local=step*local;
                position+=delta;
                let active=change.advance(1./hz as f32,local*delta,step);
                let feet=[0,1].map(|k| change.sample(k,Footprint{
                    print:Vec3::new(-0.28+0.56*k as f32,0.,a[k].print.z),
                    rotation:Quat::IDENTITY,
                },0.065));
                let t=i as f32/hz as f32;
                if t<0.18 {
                    let old=position+local.conjugate()*feet[0].print;
                    assert!(old.distance(a[0].print)<1e-5);
                    assert!(local.dot(feet[0].rotation).abs()>0.99999);
                }
                assert!(feet[0].print.y.min(feet[1].print.y)<0.009);
                for k in 0..2 {moving[k]|=feet[k].print.y>0.023;}
                if !active {
                    assert!(t>=0.399 && t<0.401+1./hz as f32);
                    assert_eq!(feet[0].print.x,-0.28);
                    break;
                }
            }
            assert_eq!(moving,[true,true]);
        }
    }
}
