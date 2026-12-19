//! A low resolution estimate of *exposure*, used to allocate detail
//! before posing joints. Rasterise the insides of broad volumes, then
//! probe the smaller features of interest. No geometry is ever rejected
//! by this heuristic. It is safe to use on independently moving actors,
//! across camera cuts, and when the estimates only roughly match a skin.
use super::*;

const W: usize = 96;
const H: usize = 54;

pub struct Exposure {
    depth: Vec<f32>,
}
impl Default for Exposure {
    fn default() -> Self {Self { depth:vec![f32::INFINITY; W*H] }}
}

pub struct Sight<'a> {
    depth: &'a mut [f32],
    view: AnimationView,
    pixels: Vec2,
}

impl Exposure {
    /// Clear previous estimates. Use a single horizon for the whole
    /// view, irrespective of animation group or team.
    pub fn begin(&mut self,view:AnimationView)->Sight<'_> {
        self.depth.fill(f32::INFINITY);
        Sight { depth:&mut self.depth,view,pixels:Sight::MID/view.tan }
    }
}

impl Sight<'_> {
    const MID:Vec2=Vec2::new(W as f32*0.5,H as f32*0.5);

    #[inline]
    fn project(&self, at:DVec3) -> (Vec2, f32) {
        let p=(at-self.view.eye).as_vec3a();
        let xy=Vec2::new(self.view.right.dot(p),self.view.up.dot(p));
        let z=self.view.forward.dot(p);
        (Self::MID + xy*(self.pixels / z.max(0.01)),z)
    }

    /// Cover an inscribed disc facing the eye. Using the centre depth
    /// keeps the test conservative where two spheres intersect. Skip
    /// volumes touching the eye, e.g. the controlled subject's head.
    #[inline]
    pub fn cover(&mut self, centre:DVec3, radius:f32) {
        let (p,z)=self.project(centre);
        if z<=radius || radius<=0. {return;}
        let half=self.pixels*(radius/z);
        let origin=p-0.5;
        let [x0,y0]=(origin-half+0.9999).as_ivec2().max(glam::IVec2::ZERO).to_array();
        let [x1,y1]=(origin+half).as_ivec2().min(glam::IVec2::new(W as i32-1,H as i32-1)).to_array();
        let inv=half.recip();
        for y in y0..=y1 {
            let dy=(y as f32-origin.y)*inv.y;
            let span=1.-dy*dy;
            let row=y as usize*W;
            for x in x0..=x1 {
                let dx=(x as f32-origin.x)*inv.x;
                if dx*dx<=span {
                    let cell=&mut self.depth[row+x as usize];
                    *cell=cell.min(z);
                }
            }
        }
    }

    /// Fraction of a disc within the frame and clear of closer volumes.
    /// Probe the rim and centre independently and blend in over a radius of
    /// depth. Small features use a centre sample rather than vanishing
    /// when a projected disc misses all cell centres.
    #[inline]
    pub fn exposed(&self, centre:DVec3, radius:f32) -> f32 {
        let (p,z)=self.project(centre);
        if z<=0.01 || radius<=0. {return 0.;}
        let half=self.pixels*(radius*0.85/z);
        let room=1./radius.max(0.15);
        let sample=|at:Vec2| {
            let ix=at.floor().as_ivec2();
            if ix.x<0 || ix.y<0 || ix.x>=W as i32 || ix.y>=H as i32 { return 0.;}
            let d=self.depth[ix.x as usize+ix.y as usize*W];
            (1.+(d-z)*room).clamp(0.,1.)
        };
        let x=Vec2::X*half.x;
        let y=Vec2::Y*half.y;
        (sample(p)*2.+sample(p-x)+sample(p+x)+sample(p-y)+sample(p+y))*(1./6.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_front_rank_hides_detail_and_a_turn_starts_fresh(){
        let mut field=Exposure::default();
        let mut frame=Frame::default();
        let camera=Camera {pos:DVec3::ZERO,yaw:0.,pitch:0.,fov_y:1.};
        let view=frame.begin(&[],camera,[1920,1080]).unwrap().animation_view();
        let a=DVec3::X*2.;
        let b=DVec3::X*4.;
        let mut sight=field.begin(view);
        for eye in [b,a,b] { sight.cover(eye,0.35); }
        assert!(sight.exposed(a,0.24)>0.95);
        assert!(sight.exposed(b,0.24)<0.05);
        assert!(sight.exposed(b+DVec3::Z*1.5,0.24)>0.95);
        assert!(sight.exposed(-b,0.24)<0.05);
        assert!(field.begin(view).exposed(b,0.24)>0.95);
    }
}
