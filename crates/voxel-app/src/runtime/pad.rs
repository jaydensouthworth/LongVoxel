//! Snapshot of the primary controller for clients with their own bindings.
//! A tap between rendered frames still produces both edges. Dropping focus
//! or disconnecting is a cancellation, never a deliberate trigger release.
use super::PadControl;
use glam::Vec2;

#[derive(Clone, Default)]
pub struct Gamepad {
    levels:[f32; PadControl::COUNT],
    held:u32,
    down:u32,
    up:u32,
    changed:bool,
    cancelled:bool,
}

impl Gamepad {
    /// Calibrated strength in [0,1] after the host dead zone.
    pub fn strength(&self,control:PadControl)->f32{
        self.levels[control as usize]
    }

    pub fn held(&self,control:PadControl)->bool{ self.held&(1<<control as u8)!=0 }
    pub fn pressed(&self,control:PadControl)->bool{ self.down&(1<<control as u8)!=0 }
    pub fn released(&self,control:PadControl)->bool{ self.up&(1<<control as u8)!=0 }
    pub fn changed(&self)->bool {self.changed}
    pub fn cancelled(&self)->bool {self.cancelled}

    /// Both sticks use screen coordinates. Right is +X and down is +Y.
    pub fn left_stick(&self)->Vec2{
        use PadControl::*;
        self.axes(LeftStickLeft,LeftStickRight,LeftStickUp,LeftStickDown)
    }
    pub fn right_stick(&self)->Vec2{
        use PadControl::*;
        self.axes(RightStickLeft,RightStickRight,RightStickUp,RightStickDown)
    }
    fn axes(&self,left:PadControl,right:PadControl,up:PadControl,down:PadControl)->Vec2{
        Vec2::new(self.strength(right)-self.strength(left),self.strength(down)-self.strength(up)).clamp_length_max(1.)
    }

    pub(crate) fn set(&mut self,k:PadControl,level:f32){
        let slot=&mut self.levels[k as usize];
        let value=if level.is_finite(){level.clamp(0.,1.)}else{0.};
        self.changed|=value!=*slot;
        *slot=value;
        let mask=1u32<<k as u8;
        // Hysteresis makes a held analogue trigger one press even
        // when it jitters near the actuation threshold.
        if self.held&mask==0 && value>=0.30{
            self.held|=mask;
            self.down|=mask;
        }else if self.held&mask!=0 && value<=0.16{
            self.held&=!mask;
            self.up|=mask;
        }
    }

    pub(crate) fn cancel(&mut self){
        let was_active=self.held!=0 || self.changed || self.levels.iter().any(|v|*v>0.);
        *self=Self{cancelled:self.cancelled||was_active,..Self::default()};
    }

    pub(super) fn finish(&mut self){
        self.down=0;
        self.up=0;
        self.changed=false;
        self.cancelled=false;
    }
}

#[cfg(test)]
mod tests{
    use super::{super::Controls,PadControl::*,*};

    #[test]
    fn sticks_preserve_magnitude_and_keep_their_sign(){
        let mut p=Gamepad::default();
        p.set(LeftStickUp,0.6);
        p.set(LeftStickRight,0.8);
        p.set(RightStickLeft,0.23);
        p.set(RightStickDown,0.11);
        p.finish();
        assert_eq!(p.left_stick(),Vec2::new(0.8,-0.6));
        assert_eq!(p.right_stick(),Vec2::new(-0.23,0.11));
        assert!(!p.changed());
    }

    #[test]
    fn trigger_actuation_and_quick_taps_survive_batching(){
        let mut p=Gamepad::default();
        p.set(RightTrigger,0.27);
        assert!(!p.pressed(RightTrigger));
        p.set(RightTrigger,0.33);
        assert!(p.pressed(RightTrigger));
        p.finish();
        for strength in [0.29,0.35,0.19] {
            p.set(RightTrigger,strength);
            assert!(p.held(RightTrigger));
            assert!(!p.pressed(RightTrigger));
            assert!(!p.released(RightTrigger));
        }
        p.set(RightTrigger,0.08);
        assert!(p.released(RightTrigger));
        p.set(South,1.);
        p.set(South,0.);
        assert!(p.pressed(South)&&p.released(South)&&!p.held(South));
    }

    #[test]
    fn loss_does_not_fire_on_release(){
        for focus in [true,false] {
            let mut c=Controls::default();
            c.focus(true);
            c.pad.set(RightTrigger,1.);
            c.pad.set(RightStickLeft,0.95);
            c.finish();
            if focus{c.focus(false);}else{c.pad.cancel();}
            assert!(c.pad.cancelled());
            assert!(!c.pad.held(RightTrigger)&&!c.pad.held(RightStickLeft));
            assert!(!c.pad.released(RightTrigger));
            assert_eq!(c.pad.right_stick(),Vec2::ZERO);
            c.finish();
            assert!(!c.pad.cancelled());
        }
    }
}
