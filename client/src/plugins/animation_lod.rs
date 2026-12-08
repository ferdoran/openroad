//! Distance animation LOD (`graphics.animation_lod`): far rigs re-pose every
//! 2nd or 4th frame instead of every frame.
//!
//! Idea: Bevy's `animate_targets` samples every clip into every bone
//! `Transform` of every playing rig each frame, and a crowd of characters is
//! most of that work. Past the range where labels and hit numbers are read, a
//! character is a few dozen pixels tall and a pose a frame or three old is not
//! visible. So such a rig skips the *bone evaluation* on some frames, and
//! nothing else:
//!
//! - its clock still runs every frame (`advance_animations`), so an attack or
//!   a death plays exactly on time and the next evaluated frame shows the pose
//!   for *now*, not a slowed-down one;
//! - every gameplay system sees the rig unchanged, because the skip lives
//!   only inside Bevy's own animation chain in `PostUpdate`: after the clock
//!   advanced, [`skip_far_poses`] takes the rig's `AnimationGraphHandle` (the
//!   one thing `animate_targets` needs, the same lever `animation_culling`
//!   uses for whole-rig pauses), and right after `animate_targets`
//!   [`restore_skipped_poses`] puts it back. `Update` next frame finds every
//!   handle where it was.
//!
//! The bones keep the pose they were last given, so a skipped frame draws
//! that pose. Rigs are staggered by entity index, so a crowd at one distance
//! spreads its evaluations over the frames rather than all landing on one.
//!
//! The local player (`AnimationCullExempt`) is never skipped, and a rig the
//! distance/off-screen gate has paused has no handle here to take.

use bevy::animation::graph::AnimationGraphHandle;
use bevy::animation::{advance_animations, animate_targets, AnimationPlayer};
use bevy::prelude::*;

use crate::commands::AnimationLibrary;
use crate::plugins::animation_culling::AnimationCullExempt;
use crate::plugins::effects::systems::main_world_camera;

/// A rig's graph handle, held for the length of one skipped evaluation.
#[derive(Component)]
pub struct SkippedPose(AnimationGraphHandle);

/// The rate tiers, read from `graphics.animation_lod` (see
/// [`crate::plugins::config::graphics::AnimationLodSettings`]).
#[derive(Resource, Clone, Copy, Debug, PartialEq)]
pub struct AnimationLod {
    /// Every frame up to here. 0 turns the LOD off.
    pub full_rate_distance: f32,
    /// Every 2nd frame up to here, every 4th beyond.
    pub half_rate_distance: f32,
}

impl Default for AnimationLod {
    fn default() -> Self {
        let settings = crate::plugins::config::graphics::AnimationLodSettings::default();
        Self {
            full_rate_distance: settings.full_rate_distance,
            half_rate_distance: settings.half_rate_distance,
        }
    }
}

impl AnimationLod {
    /// Evaluate one frame in this many, at `distance` from the camera.
    pub fn interval(&self, distance: f32) -> u32 {
        if self.full_rate_distance <= 0.0 || distance <= self.full_rate_distance {
            1
        } else if distance <= self.half_rate_distance {
            2
        } else {
            4
        }
    }
}

/// Whether a rig with this stagger key evaluates on `frame`.
fn evaluates_on(frame: u32, key: u32, interval: u32) -> bool {
    frame.wrapping_add(key) % interval == 0
}

/// Takes the graph handle off every far rig that is not due this frame, so
/// `animate_targets` leaves its bones alone. Runs after the clocks advanced.
#[allow(clippy::type_complexity)]
pub fn skip_far_poses(
    mut commands: Commands,
    lod: Res<AnimationLod>,
    cameras: Query<(&Camera, &bevy::camera::RenderTarget, &GlobalTransform), With<Camera3d>>,
    roots: Query<
        (Entity, &GlobalTransform, &AnimationGraphHandle),
        (
            With<AnimationPlayer>,
            With<AnimationLibrary>,
            Without<AnimationCullExempt>,
        ),
    >,
    mut frame: Local<u32>,
) {
    *frame = frame.wrapping_add(1);
    if lod.full_rate_distance <= 0.0 {
        return;
    }
    let Some(camera) = main_world_camera(&cameras) else {
        return;
    };
    let eye = camera.translation();
    for (root, global, graph) in &roots {
        let interval = lod.interval(global.translation().distance(eye));
        if !evaluates_on(*frame, root.index_u32(), interval) {
            commands
                .entity(root)
                .insert(SkippedPose(graph.clone()))
                .remove::<AnimationGraphHandle>();
        }
    }
}

/// Gives every rig skipped this frame its graph handle back.
pub fn restore_skipped_poses(mut commands: Commands, skipped: Query<(Entity, &SkippedPose)>) {
    for (root, SkippedPose(graph)) in &skipped {
        commands
            .entity(root)
            .insert(graph.clone())
            .remove::<SkippedPose>();
    }
}

/// Mirrors `graphics.animation_lod` into [`AnimationLod`] (live).
fn apply_animation_lod(
    config: Option<Res<crate::plugins::config::ClientConfig>>,
    mut lod: ResMut<AnimationLod>,
) {
    let Some(config) = config.filter(|config| config.is_changed()) else {
        return;
    };
    let settings = &config.graphics.animation_lod;
    lod.set_if_neq(AnimationLod {
        full_rate_distance: settings.full_rate_distance,
        half_rate_distance: settings.half_rate_distance,
    });
}

pub struct AnimationLodPlugin;

impl Plugin for AnimationLodPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<AnimationLod>()
            .add_systems(Update, apply_animation_lod)
            .add_systems(
                PostUpdate,
                (
                    skip_far_poses
                        .after(advance_animations)
                        .before(animate_targets),
                    restore_skipped_poses.after(animate_targets),
                ),
            );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tiers_follow_the_distance() {
        let lod = AnimationLod {
            full_rate_distance: 600.0,
            half_rate_distance: 1200.0,
        };
        assert_eq!(lod.interval(0.0), 1);
        assert_eq!(lod.interval(600.0), 1);
        assert_eq!(lod.interval(600.1), 2);
        assert_eq!(lod.interval(1200.0), 2);
        assert_eq!(lod.interval(5000.0), 4);
        let off = AnimationLod {
            full_rate_distance: 0.0,
            ..lod
        };
        assert_eq!(off.interval(5000.0), 1);
    }

    /// A rig evaluates exactly once per interval, and rigs with consecutive
    /// keys take turns instead of evaluating on the same frame.
    #[test]
    fn evaluations_are_spread_over_the_interval() {
        for interval in [1, 2, 4] {
            for key in 0..8 {
                let due = (0..interval * 3)
                    .filter(|&frame| evaluates_on(frame, key, interval))
                    .count();
                assert_eq!(due as u32, 3, "key {key}, interval {interval}");
            }
        }
        let due_on_frame_0 = (0..4).filter(|&key| evaluates_on(0, key, 4)).count();
        assert_eq!(due_on_frame_0, 1);
    }

    /// Through Bevy's own animation chain: a far rig's bone is re-posed on
    /// one frame in four, its clock still advances every frame, and its graph
    /// handle is back on the rig after every frame, where `Update` looks.
    #[test]
    fn a_far_rig_skips_poses_but_keeps_its_clock() {
        use bevy::animation::animation_curves::AnimatableCurve;
        use bevy::animation::graph::AnimationGraph;
        use bevy::animation::{animated_field, AnimatedBy, AnimationClip, AnimationTargetId};
        use bevy::camera::RenderTarget;
        use bevy::curve::{FunctionCurve, Interval};
        use bevy::time::TimeUpdateStrategy;
        use bevy::window::WindowRef;
        use std::time::Duration;

        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            bevy::transform::TransformPlugin,
            bevy::animation::AnimationPlugin,
            AnimationLodPlugin,
        ))
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
            10,
        )));
        app.world_mut().spawn((
            Camera3d::default(),
            Camera::default(),
            RenderTarget::Window(WindowRef::Primary),
            Transform::default(),
        ));

        let bone_name = Name::new("bone");
        let target = AnimationTargetId::from_name(&bone_name);
        let mut clip = AnimationClip::default();
        clip.add_curve_to_target(
            target,
            AnimatableCurve::new(
                animated_field!(Transform::translation),
                FunctionCurve::new(Interval::new(0.0, 10.0).unwrap(), |t| Vec3::X * t),
            ),
        );
        let clip = app
            .world_mut()
            .resource_mut::<Assets<AnimationClip>>()
            .add(clip);
        let (graph, node) = AnimationGraph::from_clip(clip);
        let graph = app
            .world_mut()
            .resource_mut::<Assets<AnimationGraph>>()
            .add(graph);
        let mut player = AnimationPlayer::default();
        player.play(node);
        // far past the half-rate distance: one evaluation in four frames
        let rig = app
            .world_mut()
            .spawn((
                player,
                AnimationGraphHandle(graph),
                AnimationLibrary {
                    entries: Vec::new(),
                },
                Transform::from_xyz(5000.0, 0.0, 0.0),
            ))
            .id();
        let bone = app
            .world_mut()
            .spawn((
                bone_name,
                target,
                AnimatedBy(rig),
                Transform::default(),
                ChildOf(rig),
            ))
            .id();

        // let the graph thread and the first frames settle
        for _ in 0..4 {
            app.update();
        }
        let mut poses = 0;
        let mut last = app.world().get::<Transform>(bone).unwrap().translation;
        let seek = |app: &App| {
            app.world()
                .get::<AnimationPlayer>(rig)
                .unwrap()
                .animation(node)
                .unwrap()
                .seek_time()
        };
        let start = seek(&app);
        for _ in 0..8 {
            app.update();
            assert!(
                app.world().get::<AnimationGraphHandle>(rig).is_some(),
                "the handle is back after the frame"
            );
            let now = app.world().get::<Transform>(bone).unwrap().translation;
            if now != last {
                poses += 1;
                // a re-pose shows the clock's current time, not a slowed one
                assert!((now.x - seek(&app)).abs() < 1e-4);
            }
            last = now;
        }
        assert_eq!(poses, 2, "posed on one frame in four");
        assert!(
            (seek(&app) - start - 0.08).abs() < 1e-4,
            "the clock ran every frame"
        );
    }
}
