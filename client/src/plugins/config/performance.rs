//! CPU-side engine knobs (`performance:`), read once while the App is built.
//!
//! Bevy sizes its task pools from the logical core count and overlaps each
//! frame's rendering with the next frame's game logic on a thread of its own
//! (pipelined rendering). Both are good on four cores and up. On the dual-core
//! CPUs of the hardware floor (ADR 0011) the render thread, the main thread,
//! the three pools and the audio thread all compete for two cores, and both
//! can cost more than they save. They stay Bevy's defaults until measured on
//! such a machine (`docs/perf-remote.md`, "Emulating a small CPU"); these keys
//! let that measurement, and a user on one, choose without a rebuild.

use serde::Deserialize;

#[derive(Deserialize, Debug, Clone, Default)]
#[serde(default)]
pub struct PerformanceSettings {
    /// Threads for Bevy's task pools in total (compute, async compute and IO),
    /// split in Bevy's own proportions. 0 (the default) lets Bevy size them
    /// from the logical core count. Restart-only.
    pub worker_threads: usize,
    /// Pipelined rendering: frame N renders on its own thread while frame
    /// N+1's game logic runs. Off renders on the main thread after the game
    /// logic: one frame less input latency and one thread less, for losing the
    /// overlap. On by default, as in Bevy. Restart-only.
    pub pipelined_rendering: PipelinedRendering,
}

#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum PipelinedRendering {
    #[default]
    On,
    Off,
}

impl PerformanceSettings {
    /// Bevy's task pool options for `worker_threads`.
    pub fn task_pool_options(&self) -> bevy::app::TaskPoolOptions {
        match self.worker_threads {
            0 => bevy::app::TaskPoolOptions::default(),
            threads => bevy::app::TaskPoolOptions::with_num_threads(threads),
        }
    }
}
