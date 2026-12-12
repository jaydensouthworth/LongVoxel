//! Line icons share a sixteen-unit construction grid. Avoids a dependency on
//! particular code points in a system font.
use super::draw::{Color, Ui};
use voxel_scene::file::Record;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Cube,
    Group,
    Camera,
    Lamp,
    Sun,
    Sound,
    Walker,
    Layers,
    World,
    Play,
    Pause,
    Stop,
    Save,
    Undo,
    Redo,
    Tune,
    Add,
    Search,
    Close,
    Chevron,
    Down,
    Move,
    Rotate,
    Scale,
    Brush,
    Frame,
    Expand,
    Restore,
    Folder,
    Import,
    Duplicate,
    Trash,
    Link,
    Eye,
    Grid,
    List,
    Command,
    Tree,
}

pub(super) fn entity(rec: &Record) -> Icon {
    use Icon::*;
    for (part, icon) in [
        ("View", Camera),
        ("Sun", Sun),
        ("Light", Lamp),
        ("Sound", Sound),
        ("Audio", Sound),
        ("Animated", Walker),
        ("MeshActor", Walker),
        ("Formation", Walker),
        ("Placed", Cube),
        ("Body", Cube),
    ] {
        if rec.parts.get(part).is_some() {
            return icon;
        }
    }
    Group
}

impl Ui<'_> {
    pub fn icon(&mut self, icon: Icon, cx: f32, cy: f32, size: f32, color: Color) {
        use Icon::*;
        let u = size / 16.;
        let anchor = |p: [f32; 2]| [cx + (p[0] - 8.) * u, cy + (p[1] - 8.) * u];
        let pen = if size > 18. { 1.65 } else { 1.4 };
        let mut path = |xy: &[[f32; 2]]| {
            for points in xy.windows(2) {
                self.line(anchor(points[0]), anchor(points[1]), pen, color);
            }
        };
        macro_rules! p{($($x:literal $y:literal),+)=>{path(&[$([$x as f32,$y as f32]),+])};}
        macro_rules! ring {
            ($cx:expr,$cy:expr,$r:expr) => {{
                let xy = std::array::from_fn::<_, 21, _>(|i| {
                    let a = i as f32 * std::f32::consts::TAU / 20.;
                    [$cx + $r * a.cos(), $cy + $r * a.sin()]
                });
                path(&xy);
            }};
        }
        match icon {
            Cube => {
                p!(8 1,14 4.3,14 11.5,8 15,2 11.5,2 4.3,8 1);
                p!(2 4.3,8 7.6,14 4.3);
                p!(8 7.6,8 15);
            }
            Group => {
                p!(1.5 4,1.5 2,5 2);
                p!(11 2,14.5 2,14.5 5);
                p!(14.5 11,14.5 14,11 14);
                p!(5 14,1.5 14,1.5 11);
                p!(5 8,11 8);
                p!(8 5,8 11);
            }
            Camera => {
                p!(1 4,10 4,10 12,1 12,1 4);
                p!(10 6,15 3.5,15 12.5,10 10);
            }
            Lamp => {
                ring!(8., 6., 4.4);
                p!(6 12.5,10 12.5);
                p!(7 15,9 15);
                p!(8 7,8 10);
            }
            Sun => {
                ring!(8., 8., 3.1);
                for i in 0..8 {
                    let (s, c) = (i as f32 * std::f32::consts::FRAC_PI_4).sin_cos();
                    path(&[[8. + 5.5 * c, 8. + 5.5 * s], [8. + 7.2 * c, 8. + 7.2 * s]]);
                }
            }
            Sound => {
                p!(1 6,4 6,8 2.5,8 13.5,4 10,1 10,1 6);
                p!(10.5 5.5,11.5 7,11.5 9,10.5 10.5);
                p!(13 3.5,14.5 6,14.5 10,13 12.5);
            }
            Walker => {
                ring!(8., 3., 1.75);
                p!(3 6,8 7,13 6);
                p!(8 7,8 10,5 15);
                p!(8 10,11 15);
            }
            Layers => {
                p!(1 5,8 1.5,15 5,8 8.5,1 5);
                p!(1 8,8 11.5,15 8);
                p!(1 11,8 14.5,15 11);
            }
            World => {
                ring!(8., 8., 6.6);
                p!(1.5 8,14.5 8);
                p!(8 1.5,6 4,5.5 8,6 12,8 14.5,10 12,10.5 8,10 4,8 1.5);
            }
            Play => {
                for i in 0..10 {
                    let x = i as f32;
                    path(&[[3.5 + x, 2. + x * 0.6], [3.5 + x, 14. - x * 0.6]]);
                }
                p!(4 2,14 8,4 14,4 2);
            }
            Pause => {
                p!(5 2.5,5 13.5,6 13.5,6 2.5);
                p!(10 2.5,10 13.5,11 13.5,11 2.5);
            }
            Stop => {
                p!(3 3,13 3,13 13,3 13,3 3);
            }
            Save => {
                p!(2 2,10.5 2,14 5.5,14 14,2 14,2 2);
                p!(5 2,5 6,10 6,10 2);
                p!(5 14,5 9,11 9,11 14);
            }
            Undo => {
                p!(5.5 2.5,2 6,5.5 9.5);
                p!(2 6,10 6,12.5 7,14 9,14 13);
            }
            Redo => {
                p!(10.5 2.5,14 6,10.5 9.5);
                p!(14 6,6 6,3.5 7,2 9,2 13);
            }
            Tune => {
                p!(1 4,5 4);
                p!(9 4,15 4);
                p!(1 12,9 12);
                p!(13 12,15 12);
                ring!(7., 4., 2.);
                ring!(11., 12., 2.);
            }
            Add => {
                p!(8 3,8 13);
                p!(3 8,13 8);
            }
            Search => {
                ring!(6.5, 6.5, 4.5);
                p!(10 10,14 14);
            }
            Close => {
                p!(3 3,13 13);
                p!(3 13,13 3);
            }
            Chevron => p!(6 4,10 8,6 12),
            Down => p!(4 6,8 10,12 6),
            Move => {
                p!(1 8,15 8);
                p!(8 1,8 15);
                p!(5.5 3.5,8 1,10.5 3.5);
                p!(5.5 12.5,8 15,10.5 12.5);
                p!(3.5 5.5,1 8,3.5 10.5);
                p!(12.5 5.5,15 8,12.5 10.5);
            }
            Rotate => {
                p!(14 8,13 5,10.5 2.5,7 2,4 3,2 6,2 10,4 13,7 14,10 13.5);
                p!(10.5 6.5,14 9,15 5);
            }
            Scale => {
                p!(2 9,7 9,7 14,2 14,2 9);
                p!(7 9,14 2);
                p!(9 2,14 2,14 7);
            }
            Brush => {
                p!(5 9,12 2,14 2,14 4,7 11,5 9,3 10,2 14,6 13,7 11);
            }
            Frame => {
                p!(1 5,1 2,5 2);
                p!(11 2,15 2,15 5);
                p!(1 11,1 14,5 14);
                p!(11 14,15 14,15 11);
                ring!(8., 8., 2.3);
            }
            Restore => {
                p!(2 6,6 6,6 2);
                p!(10 2,10 6,14 6);
                p!(14 10,10 10,10 14);
                p!(6 14,6 10,2 10);
            }
            Expand => {
                p!(2 6,2 2,6 2);
                p!(10 2,14 2,14 6);
                p!(14 10,14 14,10 14);
                p!(6 14,2 14,2 10);
            }
            Folder => {
                p!(1 13,1 3,6 3,8 5,15 5,15 13,1 13);
                p!(1 7,15 7);
            }
            Import => {
                p!(8 1,8 10);
                p!(4 6,8 10,12 6);
                p!(2 10,2 14,14 14,14 10);
            }
            Duplicate => {
                p!(5 5,14 5,14 14,5 14,5 5);
                p!(2 11,2 2,11 2);
            }
            Trash => {
                p!(2 4,14 4);
                p!(6 2,10 2);
                p!(4 4,5 14,11 14,12 4);
                p!(8 7,8 11);
            }
            Link => {
                p!(8 5,10 3,12 2,14 4,13 6,11 8);
                p!(5 8,3 10,2 12,4 14,6 13,8 11);
                p!(5 11,11 5);
            }
            Eye => {
                p!(1 8,4 5,8 4,12 5,15 8,12 11,8 12,4 11,1 8);
                ring!(8., 8., 2.);
            }
            List => {
                for y in [3., 8., 13.] {
                    path(&[[1., y], [3., y]]);
                    path(&[[5., y], [15., y]]);
                }
            }
            Grid => {
                for x in [2., 9.] {
                    for y in [2., 9.] {
                        path(&[[x, y], [x + 5., y], [x + 5., y + 5.], [x, y + 5.], [x, y]]);
                    }
                }
            }
            Command => {
                p!(2 4,6 8,2 12);
                p!(8 12,14 12);
            }
            Tree => {
                p!(3 2,3 12,8 12);
                p!(3 5,8 5);
                p!(9 3,14 3,14 7,9 7,9 3);
                p!(9 10,14 10,14 14,9 14,9 10);
            }
        }
    }
}
