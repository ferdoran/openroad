//! Dynamic resolution (`graphics.dynamic_resolution`): the 3D render scale
//! follows the frame time.
//!
//! Idea: the render scale (`camera::apply_render_scale`) is already the
//! largest GPU lever, and it resizes its offscreen target live. A fixed value
//! has to be chosen for the heaviest view, a crowded town at noon, and then
//! wastes sharpness everywhere else. So a small controller steps the scale
//! down while frames run long *and the GPU is the reason*, and back up once
//! there is headroom, between `min_scale` and `max_scale`. The HUD stays
//! native either way.
//!
//! "The GPU is the reason" is read off the swapchain acquire
//! (`render/pipeline/acquire_ms`, `diagnostics::PipelineDiagnosticsPlugin`):
//! the render thread only waits there when the GPU still holds every
//! swapchain image. A CPU-bound frame (streaming, animation, a dual-core)
//! barely waits there, and shrinking the image would not shorten it, so the
//! controller never lowers the scale for it.
//!
//! Steps are 0.05 and at least two seconds apart, and the scale only climbs
//! again some seconds after its last drop, so it settles instead of
//! oscillating around the target.

use std::time::Duration;

use bevy::diagnostic::DiagnosticsStore;
use bevy::prelude::*;

use crate::plugins::config::graphics::DynamicResolutionSettings;
use crate::plugins::config::ClientConfig;
use crate::plugins::diagnostics::{PipelineDiagnosticsPlugin, PIPELINE_ACQUIRE};

pub struct DynamicResolutionPlugin;

impl Plugin for DynamicResolutionPlugin {
    /// Registered after the diagnostics tier (`main.rs`): that tier brings the
    /// pipeline timings itself, and a second registration would panic. They
    /// come in here whenever the tier did not, whatever the config says, so
    /// switching dynamic resolution on mid-session has its GPU-bound signal.
    /// They are four atomic stores a frame.
    fn build(&self, app: &mut App) {
        // Only in the world: the intro, the character select and the asset
        // loading before them run long, GPU-heavy frames that say nothing
        // about the world's, and would start the session at `min_scale`.
        app.init_resource::<DynamicRenderScale>().add_systems(
            Update,
            control_render_scale.run_if(crate::scenes::in_playable_world),
        );
        if !app.is_plugin_added::<PipelineDiagnosticsPlugin>() {
            app.add_plugins(PipelineDiagnosticsPlugin);
        }
    }
}

/// The scale the controller wants, read by `camera::apply_render_scale` in
/// place of the configured one. `None` while dynamic resolution is off.
#[derive(Resource, Default)]
pub struct DynamicRenderScale(pub Option<f32>);

const STEP: f32 = 0.05;
/// Frames longer than the target by this factor count as too slow.
const SLOW: f32 = 1.1;
/// Frames shorter than the target by this factor leave room to sharpen.
const FAST: f32 = 0.8;
/// A frame is GPU-bound when at least this share of it is spent waiting for
/// a swapchain image.
const GPU_BOUND_SHARE: f32 = 0.2;
const MIN_INTERVAL: Duration = Duration::from_secs(2);
/// After a drop, how long the scale waits before it may climb again.
const CLIMB_HOLDOFF: Duration = Duration::from_secs(6);
/// Weight of the newest frame in the frame-time average.
const EMA_WEIGHT: f32 = 0.1;

/// The controller's state. Plain data, so the stepping is testable.
#[derive(Default)]
struct Controller {
    scale: Option<f32>,
    frame_ms: Option<f32>,
    last_change: Option<Duration>,
    last_drop: Option<Duration>,
}

impl Controller {
    /// One frame: folds `frame_ms` into the average and returns the scale to
    /// render at. `acquire_ms` is `None` when the pipeline timings are not
    /// registered; the scale then never drops, as a CPU-bound frame's would
    /// not.
    fn step(
        &mut self,
        now: Duration,
        frame_ms: f32,
        acquire_ms: Option<f32>,
        configured: f32,
        settings: &DynamicResolutionSettings,
    ) -> f32 {
        let (min, max) = settings.range();
        let scale = *self
            .scale
            .get_or_insert_with(|| quantize(configured.clamp(min, max)));
        let average = match self.frame_ms {
            Some(average) => average + (frame_ms - average) * EMA_WEIGHT,
            None => frame_ms,
        };
        self.frame_ms = Some(average);

        let since = |at: Option<Duration>| at.map_or(Duration::MAX, |at| now.saturating_sub(at));
        if since(self.last_change) < MIN_INTERVAL {
            return scale;
        }
        let target = 1000.0 / settings.target_fps.max(1.0);
        let gpu_bound = acquire_ms.is_some_and(|wait| wait >= average * GPU_BOUND_SHARE);
        let next = if average > target * SLOW && gpu_bound && scale > min {
            self.last_drop = Some(now);
            quantize((scale - STEP).max(min))
        } else if average < target * FAST && scale < max && since(self.last_drop) >= CLIMB_HOLDOFF {
            quantize((scale + STEP).min(max))
        } else {
            return scale;
        };
        self.scale = Some(next);
        self.last_change = Some(now);
        next
    }
}

/// Rounded to the step grid, so the offscreen target is only ever one of a
/// few sizes.
fn quantize(scale: f32) -> f32 {
    (scale / STEP).round() * STEP
}

fn control_render_scale(
    time: Res<Time<Real>>,
    config: Res<ClientConfig>,
    store: Option<Res<DiagnosticsStore>>,
    mut dynamic: ResMut<DynamicRenderScale>,
    mut controller: Local<Controller>,
) {
    let settings = &config.graphics.dynamic_resolution;
    if !settings.enabled {
        if dynamic.0.is_some() {
            dynamic.0 = None;
            *controller = Controller::default();
        }
        return;
    }
    let acquire_ms = store
        .as_deref()
        .and_then(|store| store.get(&PIPELINE_ACQUIRE))
        .and_then(|diagnostic| diagnostic.average())
        .map(|ms| ms as f32);
    let scale = controller.step(
        time.elapsed(),
        time.delta_secs() * 1000.0,
        acquire_ms,
        config.graphics.render_scale.factor(),
        settings,
    );
    if dynamic.0 != Some(scale) {
        if dynamic.0.is_some() {
            debug!("dynamic resolution: render scale {scale:.2}");
        }
        dynamic.0 = Some(scale);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> DynamicResolutionSettings {
        DynamicResolutionSettings {
            enabled: true,
            target_fps: 50.0, // 20 ms
            min_scale: 0.5,
            max_scale: 1.0,
        }
    }

    /// Runs `secs` of 60 Hz frames at `frame_ms`, returning the last scale.
    fn run(
        controller: &mut Controller,
        start: f32,
        secs: f32,
        frame_ms: f32,
        acquire_ms: Option<f32>,
    ) -> f32 {
        let mut scale = 0.0;
        let mut t = start;
        while t < start + secs {
            scale = controller.step(
                Duration::from_secs_f32(t),
                frame_ms,
                acquire_ms,
                0.75,
                &settings(),
            );
            t += 1.0 / 60.0;
        }
        scale
    }

    #[test]
    fn starts_at_the_configured_scale() {
        let mut controller = Controller::default();
        assert_eq!(run(&mut controller, 0.0, 0.1, 20.0, Some(0.0)), 0.75);
    }

    #[test]
    fn a_gpu_bound_slow_frame_steps_down_to_the_floor_and_no_further() {
        let mut controller = Controller::default();
        let after_3s = run(&mut controller, 0.0, 3.0, 30.0, Some(15.0));
        assert!(after_3s < 0.75, "{after_3s}");
        let much_later = run(&mut controller, 3.0, 60.0, 30.0, Some(15.0));
        assert_eq!(much_later, 0.5);
    }

    #[test]
    fn a_cpu_bound_slow_frame_never_lowers_the_scale() {
        let mut controller = Controller::default();
        assert_eq!(run(&mut controller, 0.0, 30.0, 30.0, Some(0.5)), 0.75);
        // and neither does a frame with no pipeline timings at all
        let mut controller = Controller::default();
        assert_eq!(run(&mut controller, 0.0, 30.0, 30.0, None), 0.75);
    }

    #[test]
    fn headroom_climbs_back_after_the_holdoff_up_to_the_ceiling() {
        let mut controller = Controller::default();
        let dropped = run(&mut controller, 0.0, 2.5, 30.0, Some(15.0));
        assert!(dropped < 0.75);
        // fast frames right after the drop: held
        assert_eq!(run(&mut controller, 2.5, 3.0, 10.0, Some(0.0)), dropped);
        // and well after it: up to max_scale
        assert_eq!(run(&mut controller, 5.5, 60.0, 10.0, Some(0.0)), 1.0);
    }

    #[test]
    fn a_frame_near_the_target_holds_still() {
        let mut controller = Controller::default();
        assert_eq!(run(&mut controller, 0.0, 30.0, 20.5, Some(10.0)), 0.75);
    }
}
