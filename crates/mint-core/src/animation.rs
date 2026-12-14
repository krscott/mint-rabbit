//! Animations: poses over time, played to preview how a model moves.

use glam::{Mat4, Vec3};

use crate::{Model, NodeId, NonEmpty, Pose, Transform};

/// One moment of an animation: a pose, and where the root node stands.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub pose: Pose,
    /// The root node's translation, in place of its own.
    pub root: Vec3,
}

impl Frame {
    /// Model-space matrix of every node of `model` at this frame.
    #[must_use]
    pub fn world_matrices(&self, model: &Model) -> Vec<Mat4> {
        let mut locals = model.local_matrices(&self.pose);
        let root = NodeId::ROOT;
        let transform = Transform {
            translation: self.root,
            ..model.node(root).transform
        };
        locals[root.index()] = transform.matrix() * Mat4::from_quat(self.pose.rotation(root));
        model.compose(&locals)
    }
}

/// A named sequence of frames shown at a fixed rate. Like a pose, an
/// animation is display-only and never exported.
#[derive(Clone, Debug, PartialEq)]
pub struct Animation {
    pub name: String,
    frames: NonEmpty<Frame>,
    /// Frames shown per second.
    rate: f32,
}

impl Animation {
    /// `frames`, shown `rate` per second.
    ///
    /// # Panics
    /// If `rate` is not finite and positive.
    #[must_use]
    pub fn new(name: String, frames: NonEmpty<Frame>, rate: f32) -> Self {
        assert!(
            rate.is_finite() && rate > 0.0,
            "animation rate {rate} must be positive"
        );
        Self { name, frames, rate }
    }

    #[must_use]
    pub fn frames(&self) -> &NonEmpty<Frame> {
        &self.frames
    }

    #[must_use]
    pub fn rate(&self) -> f32 {
        self.rate
    }

    /// The frame shown `seconds` after the start, looping.
    #[must_use]
    pub fn frame_at(&self, seconds: f64) -> usize {
        let n = self.frames.len();
        let i = (seconds * f64::from(self.rate))
            .floor()
            .rem_euclid(n as f64);
        // Within 0..n, but float rounding of a value just below n can round up.
        (i as usize).min(n - 1)
    }
}

#[cfg(test)]
mod tests {
    use glam::Quat;

    use super::*;

    fn frame(root: Vec3) -> Frame {
        Frame {
            pose: Pose::default(),
            root,
        }
    }

    #[test]
    fn frames_loop_at_the_rate() {
        let frames = NonEmpty::from_vec(vec![frame(Vec3::ZERO); 3]).unwrap();
        let a = Animation::new("a".into(), frames, 30.0);
        assert_eq!(a.frame_at(0.0), 0);
        assert_eq!(a.frame_at(1.5 / 30.0), 1);
        assert_eq!(a.frame_at(3.0 / 30.0), 0);
        assert_eq!(a.frame_at(-0.5 / 30.0), 2);
    }

    #[test]
    fn a_frame_moves_the_root_and_turns_nodes() {
        let mut model = Model::new(
            "root",
            Transform::from_translation(Vec3::new(0.0, 5.0, 0.0)),
        );
        let child = model.add_child(NodeId::ROOT, "child", Transform::from_translation(Vec3::X));
        let mut f = frame(Vec3::new(0.0, 7.0, 0.0));
        f.pose
            .set_rotation(NodeId::ROOT, Quat::from_rotation_y(std::f32::consts::PI));
        let world = f.world_matrices(&model);
        let at = world[child.index()].transform_point3(Vec3::ZERO);
        assert!(at.abs_diff_eq(Vec3::new(-1.0, 7.0, 0.0), 1e-5), "{at}");
    }
}
