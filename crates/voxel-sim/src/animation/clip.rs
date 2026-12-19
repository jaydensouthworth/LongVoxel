use super::{between, Pose};
use glam::{Quat, Vec3};

/// Net root motion of one clip in the model's starting frame.
#[derive(Clone, Copy, Debug)]
pub struct Motion {
    pub seconds: f32,
    pub travel: Vec3,
    pub yaw: f32,
}

impl Motion {
    pub fn velocity(self) -> Vec3 {
        self.travel / self.seconds
    }
}

/// A shared, random-access clip. No heap allocation, aligned reads,
/// animation cache or previous sample is required. LVM1 little endian
/// header: tag, u16 joint and curve counts, u32 frame count, f32
/// duration, XYZ travel, yaw. Uniform frames include both endpoints.
/// Keys: XYZ in 1/8192 metres, XYZW snorm16, scalar curves in 1/8192.
#[derive(Clone, Copy, Debug)]
pub struct Clip<'a, const JOINTS: usize, const TRACKS: usize = 0> {
    data: &'a [u8],
    intervals: usize,
    pub motion: Motion,
}

const HEADER: usize = 32;

const fn word(bytes: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
}

const fn real(bytes: &[u8], off: usize) -> f32 {
    f32::from_bits(word(bytes, off))
}

fn small(bytes: &[u8], at: usize) -> f32 {
    i16::from_le_bytes([bytes[at], bytes[at + 1]]) as f32
}

fn curve(a: &[u8], b: &[u8], t: f32, i: usize) -> f32 {
    let v = small(a, i);
    (v + (small(b, i) - v) * t) * (1. / 8192.)
}

fn rotation(bytes: &[u8]) -> Quat {
    Quat::from_xyzw(
        small(bytes, 0),
        small(bytes, 2),
        small(bytes, 4),
        small(bytes, 6),
    ) * (1. / 32767.)
}

impl<'a, const J: usize, const T: usize> Clip<'a, J, T> {
    const STRIDE: usize = 6 + 8 * J + 2 * T;

    /// Validate embedded clips at compile time, or check an external
    /// byte buffer once at load. Bad orientations cannot enter a pose.
    pub const fn read(bytes: &'a [u8]) -> Option<Self> {
        if bytes.len() < HEADER
            || word(bytes, 0) != u32::from_le_bytes(*b"LVM1")
            || (word(bytes, 4) & 0xffff) as usize != J
            || (word(bytes, 4) >> 16) as usize != T
        {
            return None;
        }
        let n = word(bytes, 8) as usize;
        let seconds = real(bytes, 12);
        let travel = Vec3::new(real(bytes, 16), real(bytes, 20), real(bytes, 24));
        let yaw = real(bytes, 28);
        if n < 2
            || (bytes.len() - HEADER) / Self::STRIDE != n
            || (bytes.len() - HEADER) % Self::STRIDE != 0
            || !seconds.is_finite()
            || seconds <= 0.
            || !yaw.is_finite()
            || !travel.x.is_finite()
            || !travel.y.is_finite()
            || !travel.z.is_finite()
        {
            return None;
        }
        let mut frame = 0;
        while frame < n {
            let mut joint = 0;
            while joint < J {
                let start = HEADER + frame * Self::STRIDE + 6 + 8 * joint;
                let mut norm = 0_i64;
                let mut i = start;
                while i < start + 8 {
                    let q = i16::from_le_bytes([bytes[i], bytes[i + 1]]) as i64;
                    norm += q * q;
                    i += 2;
                }
                if norm < 32764 * 32764 || norm > 32770 * 32770 {
                    return None;
                }
                joint += 1;
            }
            frame += 1;
        }
        Some(Self {
            data: bytes,
            intervals: n - 1,
            motion: Motion {
                seconds,
                travel,
                yaw,
            },
        })
    }

    fn frames(self, phase: f32) -> (&'a [u8], &'a [u8], f32) {
        let f = phase.max(0.).min(1.) * self.intervals as f32;
        let index = (f as usize).min(self.intervals - 1);
        let t = f - index as f32;
        let start = HEADER + index * Self::STRIDE;
        let (a, b) = self.data[start..start + 2 * Self::STRIDE].split_at(Self::STRIDE);
        (a, b, t)
    }

    /// Sample only translation for a controller or a collision sweep.
    /// Shares the clamped timeline and quantization of the full pose.
    pub fn root_at(self, phase: f32) -> Vec3 {
        let (a, b, t) = self.frames(phase);
        let scalar = |i| curve(a, b, t, i);
        Vec3::new(scalar(0), scalar(2), scalar(4))
    }

    /// Normalized, clamped time for a one-shot or the exact end of a
    /// cycle. Interpolate the packed values directly and normalize once.
    pub fn at(self, phase: f32) -> Pose<J, T> {
        let (a, b, t) = self.frames(phase);
        let scalar = |i| curve(a, b, t, i);
        Pose {
            root: Vec3::new(scalar(0), scalar(2), scalar(4)),
            rotations: std::array::from_fn(|j| {
                let i = 6 + j * 8;
                between(rotation(&a[i..]), rotation(&b[i..]), t)
            }),
            tracks: std::array::from_fn(|i| scalar(6 + 8 * J + i * 2)),
        }
    }

    /// Cycles may be traversed in either direction.
    pub fn looping(self, cycles: f32) -> Pose<J, T> {
        self.at(cycles.rem_euclid(1.))
    }
}
