//! Evaluates the shared `cKF` keyframe animations, matching
//! `cKF_SkeletonInfo_R_play` and `cKF_KeyCalc` in the decomp.

use glam::{EulerRot, Quat, Vec3};
use mint_core::{Animation, Frame, NodeId, NonEmpty, Pose};

use crate::c::{CFile, Init};

/// Poses the game shows per second: it ticks 60 times a second, and
/// villager animations advance half a frame a tick (30 frames a second,
/// `cKF_FRAMERATE`).
const RATE: f32 = 60.0;
/// Ticks a villager animation takes per frame: it advances half a frame a
/// tick.
const TICKS_PER_FRAME: u32 = 2;

const ROT_X: u8 = 1 << 2;
const TRANS_X: u8 = 1 << 5;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AnimError {
    #[error("animation {0} not found")]
    Missing(String),
    #[error("animation {name}: {problem}")]
    Malformed { name: String, problem: String },
}

/// Reads a value stored in an `s16` table, accepting the signed or the
/// unsigned spelling (`-175` or `0xFF51`).
fn s16(v: i64) -> Option<i64> {
    let bits = u16::try_from(v)
        .ok()
        .or_else(|| i16::try_from(v).ok().map(|v| v as u16))?;
    Some(i64::from(bits as i16))
}

struct Tables {
    /// How many frames the animation has, numbered from 1.
    frames: u16,
    flags: Vec<i64>,
    data: Vec<i64>,
    keys: Vec<i64>,
    fixed: Vec<i64>,
}

/// The fields of `aNPC_Animation_c` `name`: the header, then start frame,
/// end frame, and mode.
fn fields<'a>(file: &'a CFile, name: &str) -> Result<&'a [Init], AnimError> {
    file.get(name)
        .ok_or_else(|| AnimError::Missing(name.to_owned()))?
        .init
        .as_list()
        .ok_or_else(|| AnimError::Malformed {
            name: name.to_owned(),
            problem: "not a brace list".to_owned(),
        })
}

/// Whether the game plays animation `name` in a loop
/// (`cKF_FRAMECONTROL_REPEAT`), wrapping from just before its last frame,
/// which repeats the first; otherwise (`cKF_FRAMECONTROL_STOP`) it stops on
/// the last.
fn repeats(file: &CFile, name: &str) -> Result<bool, AnimError> {
    let mode = fields(file, name)?.get(3);
    match mode.and_then(|e| e.as_expr()).and_then(|e| e.as_ident()) {
        Some("cKF_FRAMECONTROL_REPEAT") => Ok(true),
        Some("cKF_FRAMECONTROL_STOP") => Ok(false),
        _ => Err(AnimError::Malformed {
            name: name.to_owned(),
            problem: format!(
                "mode {} is not cKF_FRAMECONTROL_REPEAT or cKF_FRAMECONTROL_STOP",
                mode.map_or_else(|| "(none)".to_owned(), ToString::to_string)
            ),
        }),
    }
}

fn tables(file: &CFile, name: &str) -> Result<Tables, AnimError> {
    let malformed = |problem: &str| AnimError::Malformed {
        name: name.to_owned(),
        problem: problem.to_owned(),
    };
    let header = fields(file, name)?
        .first()
        .and_then(|h| h.as_list())
        .ok_or_else(|| malformed("header is not a brace list"))?;
    let table = |i: usize| -> Result<Vec<i64>, AnimError> {
        let sym = header
            .get(i)
            .and_then(|e| e.as_expr())
            .and_then(|e| e.as_ident())
            .ok_or_else(|| malformed("table reference is not a name"))?;
        // An animation with nothing keyed has no key or data table.
        if sym == "NULL" && matches!(i, 1 | 2) {
            return Ok(Vec::new());
        }
        file.get(sym)
            .and_then(|d| d.init.as_ints())
            .and_then(|v| {
                // The flag table is u8; the others are s16.
                if i == 0 {
                    v.into_iter()
                        .map(|v| u8::try_from(v).ok().map(i64::from))
                        .collect()
                } else {
                    v.into_iter().map(s16).collect()
                }
            })
            .ok_or_else(|| {
                malformed(&format!(
                    "table {sym} is missing or has values out of range"
                ))
            })
    };
    let frames = header
        .get(5)
        .and_then(|e| e.as_expr())
        .and_then(crate::c::Expr::as_int)
        .and_then(|n| u16::try_from(n).ok())
        .filter(|&n| n > 0)
        .ok_or_else(|| malformed("frame count is not a positive number"))?;
    Ok(Tables {
        frames,
        flags: table(0)?,
        data: table(1)?,
        keys: table(2)?,
        fixed: table(3)?,
    })
}

/// An animation's values at one frame.
#[derive(Debug, PartialEq)]
pub struct Sample {
    /// The root joint's translation.
    pub root: [f32; 3],
    /// Each joint's (x, y, z) rotation in degrees, applied in Z, Y, X order.
    pub rotations: Vec<[f32; 3]>,
}

impl Sample {
    /// The rotations as a pose of the joints, which are nodes by index.
    pub fn pose(&self) -> Pose {
        let mut pose = Pose::default();
        for (i, [x, y, z]) in self.rotations.iter().enumerate() {
            pose.set_rotation(
                NodeId(i as u32),
                Quat::from_euler(
                    EulerRot::ZYX,
                    z.to_radians(),
                    y.to_radians(),
                    x.to_radians(),
                ),
            );
        }
        pose
    }
}

/// The poses of animation `name` from `file` that the game shows, a tick
/// apart, for a skeleton of `joints` joints, whose nodes are the joints by
/// index.
pub fn animation(file: &CFile, name: &str, joints: usize) -> Result<Animation, AnimError> {
    let t = tables(file, name)?;
    // Ticks from frame 1 to the last frame.
    let span = u32::from(t.frames - 1) * TICKS_PER_FRAME;
    // A looping animation wraps before its last frame, which repeats the
    // first.
    let ticks = if repeats(file, name)? && span > 0 {
        0..span
    } else {
        0..span + 1
    };
    let frames = ticks
        .map(|tick| {
            let s = sample_tables(&t, name, joints, 1.0 + tick as f32 / TICKS_PER_FRAME as f32)?;
            Ok(Frame {
                pose: s.pose(),
                root: Vec3::from(s.root),
            })
        })
        .collect::<Result<Vec<_>, AnimError>>()?;
    let frames = NonEmpty::from_vec(frames).expect("the frame count is positive");
    Ok(Animation::new(name.to_owned(), frames, RATE))
}

/// Samples animation `name` from `file` at `frame` for a skeleton of
/// `joints` joints.
pub fn sample(file: &CFile, name: &str, joints: usize, frame: f32) -> Result<Sample, AnimError> {
    sample_tables(&tables(file, name)?, name, joints, frame)
}

fn sample_tables(t: &Tables, name: &str, joints: usize, frame: f32) -> Result<Sample, AnimError> {
    let malformed = |problem: String| AnimError::Malformed {
        name: name.to_owned(),
        problem,
    };
    if t.flags.len() < joints {
        return Err(malformed(format!(
            "{} joint flags for {joints} joints",
            t.flags.len()
        )));
    }
    let mut keys = t.keys.iter().copied();
    let mut fixed = t.fixed.iter().copied();
    let mut data_index = 0usize;
    let mut value = |animated: bool| -> Result<f32, AnimError> {
        if animated {
            let n = keys
                .next()
                .ok_or_else(|| malformed("key table too short".into()))?;
            let n =
                usize::try_from(n).map_err(|_| malformed(format!("key count {n} is negative")))?;
            let v = key_value(&t.data, data_index, n, frame)
                .ok_or_else(|| malformed("data table too short".into()))?;
            data_index = data_index.saturating_add(n);
            Ok(f32::from(v))
        } else {
            fixed
                .next()
                .map(|v| v as f32)
                .ok_or_else(|| malformed("fixed table too short".into()))
        }
    };

    // The root translation comes first.
    let mut translation = [0.0; 3];
    for (axis, out) in translation.iter_mut().enumerate() {
        *out = value(t.flags[0] as u8 & (TRANS_X >> axis) != 0)?;
    }
    let mut rotations = Vec::with_capacity(joints);
    for &flags in &t.flags[..joints] {
        let mut rot = [0.0; 3];
        for (axis, out) in rot.iter_mut().enumerate() {
            // Stored in tenths of a degree.
            *out = value(flags as u8 & (ROT_X >> axis) != 0)? * 0.1;
        }
        rotations.push(rot);
    }
    Ok(Sample {
        root: translation,
        rotations,
    })
}

/// `cKF_KeyCalc`: Hermite interpolation over `(frame, value, tangent)` keys.
fn key_value(data: &[i64], start: usize, n: usize, frame: f32) -> Option<i16> {
    let end = start.checked_add(n)?.checked_mul(3)?;
    let keys: Vec<[f32; 3]> = data
        .get(start.checked_mul(3)?..end)?
        .chunks(3)
        .map(|k| [k[0] as f32, k[1] as f32, k[2] as f32])
        .collect();
    let (first, last) = (keys.first()?, keys.last()?);
    if first[0] >= frame {
        return Some(first[1] as i16);
    }
    if last[0] <= frame {
        return Some(last[1] as i16);
    }
    let next = keys.iter().position(|k| k[0] > frame)?;
    let (a, b) = (keys[next - 1], keys[next]);
    let span = b[0] - a[0];
    if span == 0.0 {
        return Some(a[1] as i16);
    }
    let t = (frame - a[0]) / span;
    // As the game rounds it: 1/30 is inexact, so dividing can differ.
    let tension = span * (1.0 / 30.0);
    let v = hermite(t, tension, a[1], b[1], a[2], b[2]);
    Some((v + 0.5) as i16)
}

/// `cKF_HermitCalc`.
fn hermite(t: f32, tension: f32, p0: f32, p1: f32, m0: f32, m1: f32) -> f32 {
    let t2 = t * t;
    let t3 = t2 * t;
    let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
    let h01 = -2.0 * t3 + 3.0 * t2;
    let h10 = t3 - 2.0 * t2 + t;
    let h11 = t3 - t2;
    h00 * p0 + h01 * p1 + (h10 * m0 + h11 * m1) * tension
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn samples_fixed_and_keyed_values() {
        // Two joints. Root: Y translation keyed; joint 0: Z rotation keyed;
        // joint 1: everything fixed.
        let file = CFile::parse_str(
            Path::new("a.c"),
            "u8 flags[] = { 16 | 1, 0 };
             s16 keys[] = { 2, 1 };
             s16 fixed[] = { 5, 7, 900, 0, 0, 0, 1800 };
             s16 data[] = { 1, 1000, 0, 9, 1050, 0, 1, 450, 0 };
             aNPC_Animation_c anim = {
                 { flags, data, keys, fixed, -1, 33 }, 1.0f, 33.0f, cKF_FRAMECONTROL_STOP,
             };",
        )
        .unwrap();
        let f = sample(&file, "anim", 2, 1.0).unwrap();
        let close = |a: &[f32], b: &[f32]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4);
        assert!(
            close(&f.rotations.concat(), &[90.0, 0.0, 45.0, 0.0, 0.0, 180.0]),
            "{f:?}"
        );
        assert!(close(&f.root, &[5.0, 1000.0, 7.0]), "{f:?}");
    }

    #[test]
    fn reads_unsigned_spellings_as_s16() {
        let file = CFile::parse_str(
            Path::new("a.c"),
            "u8 flags[] = { 0 };
             s16 keys[] = { 0 };
             s16 data[] = { 0 };
             s16 fixed[] = { 0, 0, 0, 0xFF51, 0, 0 };
             aNPC_Animation_c anim = {
                 { flags, data, keys, fixed, -1, 1 }, 1.0f, 1.0f, cKF_FRAMECONTROL_STOP,
             };",
        )
        .unwrap();
        let rotations = sample(&file, "anim", 1, 1.0).unwrap().rotations;
        assert!((rotations[0][0] + 17.5).abs() < 1e-4, "{rotations:?}");
    }

    #[test]
    fn an_animation_holds_a_pose_per_tick() {
        // Root Y keyed from 1000 at frame 1 to 1050 at frame 3.
        let file = CFile::parse_str(
            Path::new("a.c"),
            "u8 flags[] = { 16 };
             s16 keys[] = { 2 };
             s16 fixed[] = { 0, 0, 0, 0, 0 };
             s16 data[] = { 1, 1000, 0, 3, 1050, 0 };
             aNPC_Animation_c anim = {
                 { flags, data, keys, fixed, -1, 3 }, 1.0f, 3.0f, cKF_FRAMECONTROL_STOP,
             };",
        )
        .unwrap();
        let a = animation(&file, "anim", 1).unwrap();
        let ys: Vec<f32> = a.frames().iter().map(|f| f.root.y).collect();
        // A tick apart: half frames.
        assert_eq!(ys, [1000.0, 1008.0, 1025.0, 1042.0, 1050.0]);
    }

    #[test]
    fn a_looping_animation_wraps_before_its_last_frame() {
        // Root Y keyed 1000, 1050, 1000 over frames 1 to 3; the game wraps
        // from frame 2.5 to frame 1, so never shows frame 3, which repeats it.
        let file = CFile::parse_str(
            Path::new("a.c"),
            "u8 flags[] = { 16 };
             s16 keys[] = { 3 };
             s16 fixed[] = { 0, 0, 0, 0, 0 };
             s16 data[] = { 1, 1000, 0, 2, 1050, 0, 3, 1000, 0 };
             aNPC_Animation_c anim = {
                 { flags, data, keys, fixed, -1, 3 }, 1.0f, 3.0f, cKF_FRAMECONTROL_REPEAT,
             };",
        )
        .unwrap();
        let a = animation(&file, "anim", 1).unwrap();
        let ys: Vec<f32> = a.frames().iter().map(|f| f.root.y).collect();
        assert_eq!(ys, [1000.0, 1025.0, 1050.0, 1025.0]);
    }

    #[test]
    fn only_playing_needs_a_known_mode() {
        let file = CFile::parse_str(
            Path::new("a.c"),
            "u8 flags[] = { 0 };
             s16 fixed[] = { 0, 0, 0, 0, 0, 0 };
             aNPC_Animation_c anim = { { flags, NULL, NULL, fixed, -1, 2 }, 1.0f, 2.0f, 7 };",
        )
        .unwrap();
        assert!(sample(&file, "anim", 1, 1.0).is_ok());
        let e = animation(&file, "anim", 1).unwrap_err().to_string();
        assert!(e.contains("mode 7"), "{e}");
    }

    #[test]
    fn hermite_hits_endpoints() {
        assert!((hermite(0.0, 1.0, 3.0, 9.0, 5.0, -2.0) - 3.0).abs() < 1e-6);
        assert!((hermite(1.0, 1.0, 3.0, 9.0, 5.0, -2.0) - 9.0).abs() < 1e-6);
    }
}
