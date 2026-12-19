//! Sample two motions per instance. Geometry, colours, impostors and the
//! 32-byte instance record remain shared across every combination.
use super::*;

pub(super) const LIMIT:usize=8;
const LAYERED:u32=1<<30;
const VIEW_MASK:u32=15<<1;
// For a layered figure reserve two more low bits of each slope.
// Snorm9 retains about a fifth of a degree of shadow-plane precision.
const UNDER_MASK:u32=(3<<5)|(3<<21);
const TRANSITION:u32=1<<7;

pub(super) struct Layers<'a>{
    pub mask:&'a [f32],
    pub views:&'a [usize],
    pub retained:&'a [usize],
}

/// Two fractional sample addresses and an overlay strength. Addresses
/// count samples, not cycles. Each group of [SAMPLES] wraps independently.
/// The layer's baked per-part mask interpolates between its two weights.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Blend {
    pub base:f32,
    pub layer:f32,
    /// Strength at joints with mask one.
    pub weight:f32,
    /// Strength at joints with mask zero. Equal values blend whole poses.
    pub under:f32,
}

/// Finish sampling a layered motion on each side of a clip boundary,
/// then interpolate the two joint transforms. No intermediate sample
/// addresses need to refer to that action.
#[derive(Clone, Copy, Debug)]
pub struct Transition {
    pub to: Blend,
    pub fraction: f32,
}

/// Interpolation endpoints in a sampled motion bank, useful for e.g.
/// synchronising attachment points and simulation with the shader.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample{
    pub first:usize,
    pub next:usize,
    pub fraction:f32,
}

impl Sample{
    fn decode(key:u32,scale:u32)->Self{
        let first=(key/scale) as usize;
        let next=first/SAMPLES*SAMPLES+(first+1)%SAMPLES;
        Self{first,next,fraction:(key%scale)as f32/scale as f32}
    }
}

impl Blend {
    pub fn single(base:f32)->Self{ Self{base,..Self::default()} }

    // 9.4 fixed point + 9.3 fixed point + 5 bits of intensity. Round
    // a final fraction *within* its own cycle, never to the next bank.
    fn packed(self,tracks:usize)->u32{
        let key=|sample:f32,scale:u32|{
            assert!((0. ..(tracks*SAMPLES)as f32).contains(&sample),"sample outside crowd tracks");
            let span=SAMPLES as u32*scale;
            let start=(sample as u32/SAMPLES as u32)*span;
            start+((sample*scale as f32).round()as u32&(span-1))
        };
        let weight=(self.weight.clamp(0.,1.)*31.).round()as u32;
        LAYERED|key(self.base,16)|(key(self.layer,8)<<13)|(weight<<25)
    }

    fn under_key(self)->u32{
        (self.under.clamp(0.,1.)*15.).round()as u32
    }

    pub fn weights(self)->[f32;2]{
        [self.under_key()as f32/15.,(self.weight.clamp(0.,1.)*31.).round()/31.]
    }

    /// Exact endpoints and weight seen by the vertex shader, including
    /// rounding. The layer mask is still to be applied per joint.
    pub fn samples(self)->(Sample,Sample,f32){
        let bits=self.packed(LIMIT);
        (Sample::decode(bits&8191,16),Sample::decode((bits>>13)&4095,8),((bits>>25)&31)as f32/31.)
    }
}

impl DrawUnit {
    // Each joint's translation is inside the convex hull of the
    // contributing samples. Unit rotations preserve distance to that
    // pivot, including when fading to another pair of tracks. Select
    // the maximum of those bounds, not the union over every possible
    // motion and live pose. Keep in step with sampleTrack in GLSL.
    pub(super) fn track_reach(&self, envelope:&[f32], transitions:&[[u32;4]])->Option<f32>{
        if self.motion & (LIVE|LAYERED)!=LAYERED || envelope.is_empty(){ return None; }
        let track=|s:Sample|{
            if s.fraction==0. {envelope[s.first]}
            else {envelope[s.first].max(envelope[s.next])}
        };
        let layers=|bits:u32, low:u32|{
            let a=track(Sample::decode(bits&8191,16));
            if bits&(31<<25)==0 && low==0 {a}
            else {a.max(track(Sample::decode((bits>>13)&4095,8)))}
        };
        if self.gradient&TRANSITION==0 {
            Some(layers(self.motion,self.gradient&UNDER_MASK))
        }else{
            let [a,b,low,_]=transitions[(self.motion&!LAYERED)as usize];
            Some(layers(a,low&15).max(layers(b,low>>4)))
        }
    }

    pub(super) fn with_tracks(mut self, blend: Blend, tracks: usize, image: u32) -> Self {
        let lower = blend.under_key();
        self.gradient = (self.gradient & !(VIEW_MASK | UNDER_MASK | TRANSITION))
            | (image << 1) | ((lower & 3) << 5) | ((lower >> 2) << 21);
        self.motion = blend.packed(tracks);
        self
    }

    pub(super) fn transition(&mut self, frame: &mut Frame, tracks: usize, from: Blend, change: Transition) {
        let index = frame.transitions.len();
        let low = from.under_key() | (change.to.under_key() << 4);
        frame.transitions.push([self.motion, change.to.packed(tracks), low,
            change.fraction.clamp(0., 1.).to_bits()]);
        self.motion = LAYERED | index as u32;
        self.gradient |= TRANSITION;
    }
}

impl Model {
    // A collector can run out of live transforms even in the foreground.
    // Recover the mesh pose that generated this exact image. Interpreting
    // its number as a time in the first loop can replay an unrelated action.
    pub(super) fn view_pose(&self, draw: DrawUnit) -> DrawUnit {
        let Some(keys) = &self.view_keys else { return draw };
        let phase = f32::from_bits(draw.motion);
        let view = (phase * self.phases as f32).round() as usize & (self.phases - 1);
        let image = (view * atlas::PHASES / self.phases) as u32;
        draw.with_tracks(Blend::single(keys[view] as f32), self.tracks, image)
    }

    /// Bake 1 to 8 motion tracks into one mesh. Store each track in
    /// sample-major order with [SAMPLES] poses per part. Mask values
    /// are in [0,1], one per pose, including each sample of each part.
    /// Select 1, 2, 4, 8 or 16 representative sample indices across
    /// the bank for directional images and projected shadows.
    pub fn bake_tracks(parts:&[Part<'_>],poses:&[Pose],views:&[usize],rounding:&[f32],mask:&[f32])->Result<Self>{
        Self::bake_tracks_retaining(parts,poses,views,rounding,mask,&[])
    }

    /// Keep the named rigid parts animated even when the rest of a
    /// figure fits in a directional image. For example the end of a
    /// fishing rod can sweep several pixels between two adjacent views.
    /// These parts reuse the original index buffer, joint transforms,
    /// material overrides, depth and lighting of the rest of the model.
    pub fn bake_tracks_retaining(parts:&[Part<'_>], poses:&[Pose], views:&[usize],
                                 rounding:&[f32], mask:&[f32], retained:&[usize])->Result<Self> {
        ensure!(retained.iter().all(|&i|i<parts.len()),"invalid retained part");
        ensure!(mask.len()==poses.len() && mask.iter().all(|x|(0. ..=1.).contains(x)),
            "invalid motion track mask");
        ensure!(!parts.is_empty() && views.iter().all(|&i|i<poses.len()/parts.len()),
            "invalid representative sample");
        ensure!(rounding.len()==parts.len() && rounding.iter().all(|x|(0. ..=1.).contains(x)),
            "invalid per-part rounding");
        Self::build(parts.iter().copied(),poses,views.len(),rounding,0,Some(Layers{mask,views,retained}))
    }
}

impl Collector<'_>{
    /// Sample a layered motion for a visible figure. Select a distant
    /// image separately using `unit.phase` in [0,1). For example, 3/8
    /// selects the fourth image of an eight-view bank. No CPU pose
    /// evaluation or per-instance joint upload is needed.
    pub fn push_blended(&mut self,model:usize,unit:Instance,gradient:Vec2,palette:u16,scale:f32,blend:Blend){
        self.push_blended_visible(model,unit,gradient,palette,scale,blend,true)
    }

    /// As [Self::push_blended], retaining the full swept visibility
    /// envelope even when refinement is unnecessary. The base mesh
    /// uses exactly the same layered joint sampling and frame clocks.
    #[allow(clippy::too_many_arguments)]
    pub fn push_blended_visible(&mut self,model:usize,unit:Instance,gradient:Vec2,palette:u16,scale:f32,blend:Blend,refine:bool){
        self.push_transition(model, unit, gradient, palette, scale, blend, None, refine);
    }

    /// Interpolate already layered poses during an animation state change.
    /// Each visible mesh in transition uses a single 16-byte record.
    #[allow(clippy::too_many_arguments)]
    pub fn push_transition(&mut self, model:usize, unit:Instance, gradient:Vec2, palette:u16,
                           scale:f32, blend:Blend, transition:Option<Transition>, refine:bool) {
        if let Some((mut draw,depth,radius))=self.project(model,unit,gradient,palette,false,scale){
            let image=(f32::from_bits(draw.motion)*16.).round()as u32&15;
            let m = &self.models[model];
            draw=draw.with_tracks(blend,m.tracks,image);
            if let Some(change) = transition {
                if m.retained!=0 || self.mesh_share(m, depth, scale) > 0 {
                    draw.transition(self.frame, m.tracks, blend, change);
                }
            }
            // A long, thin attachment inflates the swept bounds but
            // does not extend the error bound of the torso towards
            // the viewer. A supplied detail span follows the subject.
            let radius=radius.min(self.models[model].span*scale);
            self.queue(model,draw,depth,radius,refine,None::<fn(&mut [PartTransform])>);
        }
    }
}

#[cfg(test)]
mod tests{
    use super::*;

    #[test]
    fn a_shadow_encloses_every_contributing_sample_and_nothing_from_other_tracks() {
        let mut reach = [1.; 4 * SAMPLES];
        reach[0] = 2.;
        reach[SAMPLES] = 40.;
        reach[2 * SAMPLES] = 3.;
        reach[3 * SAMPLES] = 4.;
        let s = |blend| DrawUnit::zeroed().with_tracks(blend, 4, 0).shared(11, true);
        // Exact final key, then the very first blend across the wrap.
        let a = Blend::single(63.0);
        assert_eq!(s(a).track_reach(&reach, &[]), Some(1.));
        assert_eq!(s(Blend::single(63.0625)).track_reach(&reach, &[]), Some(2.));
        let mut b = Blend { layer:191.875, ..a };
        assert_eq!(s(b).track_reach(&reach,&[]),Some(1.));
        b.under=1.;
        assert_eq!(s(b).track_reach(&reach,&[]),Some(3.));
        b.under=0.;
        b.weight=0.1;
        let mut advancing=s(b);
        assert_eq!(advancing.track_reach(&reach,&[]),Some(3.));

        let mut frame=Frame::default();
        let to=Blend {base: 98., layer: 192., weight: 0., under: 0.27 };
        advancing.transition(&mut frame,4,b,Transition {to, fraction: 0.01});
        assert_eq!(advancing.track_reach(&reach,&frame.transitions),Some(4.));
        advancing.motion |= LIVE;
        assert_eq!(advancing.track_reach(&reach,&[]),None);
        assert_eq!(s(a).track_reach(&[],&[]),None);
    }

    #[test]
    fn rounding_cannot_cross_tracks(){
        for page in 0..LIMIT{
            let start=(page*SAMPLES)as f32;
            let b=Blend{base:start+63.765,layer:start+63.97,weight:1.,under:0.};
            assert_eq!(b.packed(LIMIT)&(LIVE|LAYERED),LAYERED);
            let (p,q,w)=b.samples();
            assert_eq!(p.first,page*SAMPLES+63);
            assert_eq!(p.next,page*SAMPLES);
            assert_eq!(p.fraction,0.75);
            assert_eq!(q.first,page*SAMPLES);
            assert_eq!(w,1.);
        }
    }

    #[test]
    fn several_motions_share_one_geometry_and_custom_views()->Result<()>{
        let parts=[Part{dims:[1;3],cells:&[2],voxel_size_m:0.099}];
        let mut poses=[Pose{translation:Vec3::ZERO,rotation:Quat::IDENTITY};2*SAMPLES];
        poses[100].translation=Vec3::Y;
        let mut mask=[1.;2*SAMPLES];
        mask[100]=0.25;
        let bake=|views:&[usize],m:&[f32]|Model::bake_tracks(&parts,&poses,views,&[0.],m);
        assert!(bake(&[1,128],&mask).is_err());
        assert!(bake(&[1,3,4],&mask).is_err());
        assert!(bake(&[0],&mask[..2]).is_err());
        let m=bake(&[0,100],&mask)?;
        assert_eq!(m.part_count(),1);
        assert_eq!(m.joints[100].translation[3],0.25);
        assert_eq!(m.view_phases(),2);
        let n=atlas::words(1);
        assert!(m.atlas[..n]!=m.atlas[n..2*n]);
        let models=[m];
        let mut frame=Frame::default();
        let cam=Camera{pos:DVec3::ZERO,yaw:0.,pitch:0.,fov_y:1.};
        let mut out=frame.begin(&models,cam,[1920,1080])?;
        let blend=Blend{base:0.625,layer:99.875,weight:0.71,under:0.46};
        for d in [2.,154.]{
            let u=Instance{at:DVec3::X*d,facing:Vec2::X,phase:0.5,uniform:[0;2],selected:false};
            out.push_blended(0,u,Vec2::ONE,0,1.,blend);
        }
        let b=&frame.batches[0];
        for draws in [&b.distant,&b.geometry]{
            assert_eq!(draws.len(),1);
            assert_eq!(draws[0].motion,blend.packed(2));
            assert_eq!(draws[0].gradient&VIEW_MASK,8<<1);
            assert_eq!(draws[0].gradient&UNDER_MASK,(3<<5)|(1<<21));
        }
        assert!(frame.poses.is_empty());

        // Moving across a wrap or between unrelated tracks must not
        // morph through the rest of the bank or evict any live rigs.
        let mut out=frame.begin(&models,cam,[1920,1080])?;
        let to=Blend{base:99.875,layer:0.625,weight:0.35,under:0.89};
        for d in [2.,154.] {
            let u=Instance{at:DVec3::X*d,facing:Vec2::X,phase:0.5,uniform:[0;2],selected:false};
            out.push_transition(0,u,Vec2::ONE,0,1.,blend,Some(Transition{to,fraction:0.3}),true);
        }
        let b=&frame.batches[0];
        assert_eq!(b.geometry[0].gradient & TRANSITION, TRANSITION);
        assert_eq!(b.geometry[0].motion, LAYERED);
        assert_eq!(b.distant[0].gradient & TRANSITION, 0);
        assert_eq!(frame.transitions, [[blend.packed(2),to.packed(2),7|(13<<4),0.3f32.to_bits()]]);
        assert_eq!(frame.posed_parts(), 0);

        // No space was reserved for a live pose. Image 1 of 2 was
        // captured at frame 100, not frame 32 in the first loop.
        let mut out=frame.begin(&models,cam,[1920,1080])?;
        let u=Instance{at:DVec3::X*2.,facing:Vec2::X,phase:0.5,uniform:[0;2],selected:false};
        assert!(!out.push_posed(0,u,Vec2::ONE,0,|_|panic!()));
        let fallback=frame.batches[0].geometry[0];
        assert_eq!(fallback.motion,Blend::single(100.).packed(2));
        assert_eq!(fallback.gradient & (VIEW_MASK|UNDER_MASK),8<<1);
        Ok(())
    }
}
