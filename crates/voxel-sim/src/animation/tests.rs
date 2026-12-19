use super::*;
use glam::Vec3;

fn data() -> Vec<u8> {
    let mut b = b"LVM1".to_vec();
    for i in [1u16, 1, 2, 0] {
        b.extend(i.to_le_bytes())
    }
    for f in [0.6f32, 3., 0., 0., 0.] {
        b.extend(f.to_le_bytes())
    }
    for i in [
        0i16, 8192, 0, 0, 0, 0, 32767, 0, 8192, 8192, 0, 0, 0, 0, -32767, 8192,
    ] {
        b.extend(i.to_le_bytes())
    }
    b
}

#[test]
fn opposite_quaternion_signs_wrap_safely() {
    let bytes = data();
    let clip = Clip::<1, 1>::read(&bytes).unwrap();
    assert!((clip.motion.velocity().x - 5.).abs() < 1e-6);
    assert_eq!(clip.at(0.5).rotations[0], Quat::IDENTITY);
    assert_eq!(clip.at(2.).tracks, [1.]);
    for phase in [-1., 0., 0.13, 0.5, 0.87, 1., 2.] {
        assert_eq!(clip.root_at(phase), clip.at(phase).root);
    }
    assert_eq!(clip.looping(-0.75).root.x, 0.25);
    assert_eq!(clip.looping(1.5).tracks, [0.5]);
    let mut p = Phase(0.96);
    p.travel(0.3, 3., 0.1, 2.);
    assert!((p.0 - 0.06).abs() < 1e-6);
    assert!(Phase(0.98).interpolate(p, 0.5).0 < 0.03);
}

#[test]
fn reject_wrong_or_incomplete_motion_data() {
    let mut bytes = data();
    for n in 0..bytes.len() {
        assert!(Clip::<1, 1>::read(&bytes[..n]).is_none())
    }
    assert!(Clip::<0, 1>::read(&bytes).is_none());
    assert!(Clip::<1, 0>::read(&bytes).is_none());
    bytes[38..46].fill(0);
    assert!(Clip::<1, 1>::read(&bytes).is_none());
}

#[test]
fn layer_and_retarget_keep_pivots_together() {
    let mut p = Pose::<3>::default();
    let mut next = p;
    next.root = Vec3::Y;
    next.rotations.fill(Quat::from_rotation_z(1.2));
    p.layer(&next, &[0], 1.);
    let mut bones = [Bone {
        parent: None,
        offset: Vec3::ZERO,
    }; 3];
    bones[1] = Bone {
        parent: Some(0),
        offset: Vec3::NEG_Y * 0.24,
    };
    bones[2] = Bone {
        parent: Some(1),
        offset: Vec3::NEG_Y * 0.18,
    };
    let joints = p.pivots(&bones);
    assert_eq!(joints[0], Vec3::ZERO);
    assert!(joints[1].x > 0.2);
    assert!((joints[2] - joints[1] + Vec3::Y * 0.18).length() < 1e-6);
    p.blend(&next, 0.5);
    assert_eq!(p.root.y, 0.5);
}

#[test]
fn unreachable_and_folded_limbs_remain_attached() {
    for target in [Vec3::ZERO, Vec3::NEG_Y * 0.39, Vec3::Y * 18., Vec3::X] {
        let s = TwoBone::solve(Vec3::ZERO, target, Vec3::X, 0.45, 0.41);
        assert!((s.joint.length() - 0.45).abs() < 1e-5);
        assert!((s.end.distance(s.joint) - 0.41).abs() < 1e-5);
    }
}

#[test]
fn stance_survives_root_motion_and_releases_under_a_shove() {
    let mut lock = FootLock::default();
    let p = Vec3::X * 0.28;
    lock.update(p, 1., Vec3::ZERO, Quat::IDENTITY, 0.12);
    let v = Vec3::X * 0.10;
    let turn = Quat::from_rotation_y(0.1);
    let fixed = lock.update(p - v, 1., v, turn, 0.12);
    assert!((turn.inverse() * (fixed + v) - p).length() < 1e-6);
    let pushed = lock.update(p, 1., Vec3::Z, Quat::IDENTITY, 0.12);
    assert!(p.distance(pushed) < 0.121);
    lock.release();
    assert_eq!(lock.update(p, 1., v, turn, 0.12), p);
}

#[test]
fn a_relative_head_turn_keeps_the_pose_and_foot_contacts() {
    let mut base = Pose::<2, 1> {
        root: Vec3::Z,
        rotations: [Quat::IDENTITY, Quat::from_rotation_x(0.42)],
        tracks: [1.],
    };
    let mut neutral = Pose::default();
    neutral.rotations[1] = Quat::from_rotation_z(0.61);
    let mut sample = neutral;
    sample.rotations[1] = -Quat::from_rotation_y(0.8) * neutral.rotations[1];
    let start = base;
    base.additive(&neutral, &sample, &[1], 0.5);
    assert_eq!(base.root, start.root);
    assert_eq!(base.tracks, start.tracks);
    assert_eq!(base.rotations[0], start.rotations[0]);
    let target = Quat::from_rotation_y(0.4) * start.rotations[1];
    assert!(base.rotations[1].dot(target).abs() > 0.999999);
}

#[test]
fn tiny_and_opposite_swings_keep_joint_ends_connected() {
    let v = Vec3::new(0.17,-1.,0.45).normalize();
    for yaw in [0.,0.0001,0.0005,0.001,0.01,0.2,1.0] {
        for from in [v,-v] {
            let to = Quat::from_rotation_y(yaw) * v;
            let q = swing(from, to);
            assert!(q.is_normalized());
            assert!((q * from - to).length()<0.000003, "{from:?} -> {to:?} via {q:?}");
        }
    }
}

#[test]
fn raising_an_arm_keeps_the_wrist_on_the_same_side_of_the_elbow() {
    let base = Pose::<3>::default();
    let mut last = None;
    for degree in 170..190 {
        let target = Pose {
            rotations: [70., 157., degree as f32].map(|a| Quat::from_rotation_z(a.to_radians())),
            ..base
        };
        let mut blend = base;
        blend.chain(&target, &[0,1,2], 0.48);
        let v = blend.rotations[2] * Vec3::X;
        if let Some(prev) = last {
            assert!(v.distance(prev) < 0.01);
        }
        last = Some(v);
    }
}

#[test]
fn a_palm_finds_the_ground_through_a_vertical_forearm() {
    let mut last=None;
    for step in -50..=50 {
        let links = [
            Vec3::new(-0.48,-0.85,0.21).normalize(),
            Vec3::new(0.001*step as f32,-1.,0.01).normalize(),
            Vec3::new(0.33,-1.,0.09).normalize(),
        ];
        let lengths=[0.29,0.24,0.15];
        let ground=[0.05-0.56,0.035-0.56,0.021-0.56];
        let end=support_plane(Vec3::Y,links,lengths,ground,[Vec3::NEG_X,Vec3::X,Vec3::X]);
        let mut p=Vec3::ZERO;
        for i in 0..3 {
            assert!(end[i].is_normalized());
            p+=lengths[i]*end[i];
            assert!(p.y>=ground[i]-0.0005);
        }
        if let Some(was)=last {assert!(p.distance(was)<0.002)}
        last=Some(p);
    }
}

#[test]
fn swing_targets_ease_into_extension_without_changing_the_pole() {
    let origin=Vec3::new(-2.,1.,0.5);
    let dir=Vec3::new(1.,2.,3.).normalize();
    let mut previous=0.;
    for i in 0..=300 {
        let d=i as f32*0.01;
        let target=origin+dir*d;
        let eased=TwoBone::soft_target(origin,target,1.,0.14);
        if d<0.86 {assert_eq!(eased,target);}
        let span=eased.distance(origin);
        assert!(span>=previous && span<1.);
        assert!((dir*span-(eased-origin)).length()<1e-6);
        let speed=span-previous;
        if i==87 {assert!(speed>0.009);}
        if i==300 {assert!(speed<0.0001);}
        previous=span;
    }
    assert_eq!(TwoBone::soft_target(Vec3::ZERO,Vec3::X*2.,1.,0.),Vec3::X);
}

#[test]
fn fading_a_chain_across_a_half_turn_keeps_its_arc(){
    let mut exit=Pose::<3>::default();
    exit.rotations[1]=Quat::from_rotation_x(0.36);
    let make=|t:f32|{
        let mut entry=Pose::<3>::default();
        let shoulder=Quat::from_rotation_y(3.05+0.24*t);
        entry.rotations=[shoulder,shoulder*Quat::from_rotation_x(0.93+t*0.22),Quat::from_rotation_z(0.14)];
        entry
    };
    let mut prior=exit;
    for i in 0..=120 {
        let t=i as f32/120.;
        let mut sample=make(t);
        sample.fade_chain(&exit,&make(0.),&[0,1],1.-t);
        for j in 0..2 {
            assert!(sample.rotations[j].dot(prior.rotations[j]).abs()>0.9996);
            if i==120{assert_eq!(sample.rotations[j],make(1.).rotations[j]);}
        }
        assert_eq!(sample.rotations[2],make(t).rotations[2]);
        prior=sample;
    }
}

#[test]
fn shared_hold_projects_into_both_reach_spheres() {
    let a=Vec3::NEG_X*0.6;
    let b=-a;
    let meet=|point|TwoBone::common_target(a,b,point,1.).unwrap();
    assert_eq!(meet(Vec3::Z*0.4),Vec3::Z*0.4);
    assert!((meet(Vec3::X*3.)-Vec3::X*0.4).length()<1e-5);
    assert!((meet(Vec3::Y*2.)-Vec3::Y*0.8).length()<1e-5);
    assert!(TwoBone::common_target(a,b,Vec3::ZERO,0.5).is_none());
    for j in -50..=50 {
        let p=meet(Vec3::new(j as f32*0.06,1.183,-0.429));
        assert!(p.distance(a).max(p.distance(b))<1.00001);
    }
}
