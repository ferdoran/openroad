//! Graphics quality presets (`graphics.preset`), layered under `config.yaml`.
//!
//! A preset is a partial YAML file (`presets/<tier>.yaml`, compiled in) that
//! [`super::ClientConfig::from_file`] adds as a config source *before* the
//! user's own file. config-rs merges sources key by key, so any key the user
//! writes wins and every key they leave out comes from the preset. A
//! `config.yaml` that sets everything explicitly therefore behaves exactly as
//! before. A fresh one copied from `config.example.yaml`, where the
//! preset-controlled keys are commented out, follows the preset.
//!
//! `auto`, the default, resolves the tier from the GPU before the App exists
//! ([`super::gpu_probe`]), because the preset decides restart-only settings
//! such as the requested wgpu features.

use serde::Deserialize;

/// The tiers, from what a Kepler/GCN1-era machine can carry (ADR 0011's
/// floor) to what a current one can.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum QualityPreset {
    /// Picked from the GPU and the host at startup; see [`tier_for`].
    #[default]
    Auto,
    Minimal,
    Low,
    Medium,
    High,
    Ultra,
}

impl QualityPreset {
    /// The preset's YAML layer. `Auto` has none of its own: it is resolved
    /// to one of the others before the config is built.
    pub fn layer(self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::Minimal => Some(include_str!("presets/minimal.yaml")),
            Self::Low => Some(include_str!("presets/low.yaml")),
            Self::Medium => Some(include_str!("presets/medium.yaml")),
            Self::High => Some(include_str!("presets/high.yaml")),
            Self::Ultra => Some(include_str!("presets/ultra.yaml")),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Ultra => "ultra",
        }
    }

    /// Position from `minimal` (0) up. `auto` is never compared.
    fn rank(self) -> u8 {
        match self {
            Self::Auto | Self::Minimal => 0,
            Self::Low => 1,
            Self::Medium => 2,
            Self::High => 3,
            Self::Ultra => 4,
        }
    }

    /// This tier, or `cap` if that is lower.
    fn at_most(self, cap: Self) -> Self {
        if cap.rank() < self.rank() {
            cap
        } else {
            self
        }
    }
}

/// The preset a config was actually built with, and why. Logged at startup.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedPreset {
    pub tier: QualityPreset,
    pub reason: String,
}

/// What the `auto` preset decides from, read off the adapter the renderer
/// will use (`gpu_probe::probe`). Plain data, so the decision is testable
/// without a GPU.
#[derive(Debug, Clone, PartialEq)]
pub struct GpuSummary {
    pub name: String,
    pub backend: String,
    pub kind: GpuKind,
    /// Compute shaders and storage buffers, which Bevy's GPU-driven paths
    /// (preprocessing, clustering) need. DX10-class GPUs on wgpu's GL 3.3
    /// backend have neither.
    pub compute: bool,
    /// The adapter runs on wgpu's GL backend.
    pub gl: bool,
}

/// `wgpu::DeviceType`, reduced to what the decision needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuKind {
    Discrete,
    Integrated,
    /// A software rasterizer or a virtualized device.
    Software,
    Unknown,
}

/// The rest of the machine, for the `auto` decision (`gpu_probe::host`). An
/// old discrete card often sits next to a dual-core CPU and 4 GB of RAM, and
/// those bound the frame (streaming, animation, ECS) as much as the GPU does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HostSummary {
    /// Logical cores (`std::thread::available_parallelism`).
    pub logical_cores: usize,
    /// Installed memory as the OS reports it, in GiB. A "4 GB" machine reads
    /// ~3.2-3.9 here once firmware and an integrated GPU have taken theirs.
    pub memory_gib: f32,
}

impl HostSummary {
    /// A machine no cap applies to. What unit tests resolve `auto` against.
    pub const UNCONSTRAINED: Self = Self {
        logical_cores: 16,
        memory_gib: 32.0,
    };
}

/// At most this many logical cores caps `auto` at `low`: a dual-core, with
/// or without Hyper-Threading, cannot run the main, render, streaming and
/// audio threads side by side at the streaming budgets of `medium`.
const FEW_CORES: usize = 2;
/// Below this much memory `auto` is capped at `low`: the 7x7 ring and
/// shorter residency of `low` are what fits a 4 GB machine next to the OS.
const LOW_MEMORY_GIB: f32 = 5.0;
/// An integrated GPU sharing at most this many logical cores gets `low`
/// rather than `medium`: a quad-core without Hyper-Threading, or a dual-core
/// with it — every laptop chip of the floor's era.
const IGPU_FEW_CORES: usize = 4;

/// Whether the adapter name is a GPU generation from the hardware floor
/// (ADR 0011): NVIDIA GeForce 600/700, AMD Radeon HD 7000/8000 and R5/R7/R9
/// 200, Intel HD Graphics of Haswell to Kaby Lake. These report the same
/// device type as a current GPU of their kind, so without the name a
/// GTX 650 resolves to `high`. Deliberately a short, coarse list: a miss
/// falls back to the device-type rule, and the log says which rule fired.
pub fn is_floor_era_gpu(name: &str) -> bool {
    let patterns = [
        // GT 640, GTX 660 Ti, GTX 770, GTX 680M, GeForce 710M
        r"(?i)\bGeForce\s+(GT|GTX|GTS)?\s*[67]\d\d(M|MX)?\b",
        // Radeon HD 7850, HD 8670M
        r"(?i)\bRadeon\s+HD\s*[78]\d{3}",
        // R7 260X, R9 270, R5 230
        r"(?i)\b(R5|R7|R9)\s+2\d\d",
        // HD Graphics 4600 / 5500 / 6000 (Haswell, Broadwell) and 510-630
        // (Skylake, Kaby Lake); "UHD Graphics" is newer and not matched
        r"(?i)(^|[^U])HD\s+Graphics\s+([4-6]\d{3}|[56][0-3]\d)\b",
    ];
    patterns
        .iter()
        .any(|pattern| regex::Regex::new(pattern).is_ok_and(|re| re.is_match(name)))
}

/// The `auto` decision. Deliberately coarse: the adapter's type and its
/// capability class are the only signals every backend reports reliably, and
/// a wrong guess is one config line to override.
/// - no compute/storage, the GL backend, or a software device → `low`
/// - a floor-era GPU ([`is_floor_era_gpu`]): integrated → `minimal`,
///   discrete → `low`
/// - an integrated GPU → `medium`, `low` with at most [`IGPU_FEW_CORES`]
/// - a discrete GPU → `high`. `ultra` is never automatic; it streams 11x11
///   regions and is for someone who asks for it.
/// - no adapter found at all → `medium`, a safe middle. The renderer will
///   report the real failure itself.
///
/// Then the host caps it: at most [`FEW_CORES`] logical cores or less than
/// [`LOW_MEMORY_GIB`] of memory → no higher than `low`.
pub fn tier_for(gpu: Option<&GpuSummary>, host: &HostSummary) -> ResolvedPreset {
    let (tier, why) = match gpu {
        None => (
            QualityPreset::Medium,
            "no GPU adapter found by the probe".to_string(),
        ),
        Some(gpu) => {
            let (tier, why) = if !gpu.compute || gpu.gl {
                (QualityPreset::Low, "no compute shaders / GL backend")
            } else {
                match (gpu.kind, is_floor_era_gpu(&gpu.name)) {
                    (GpuKind::Software, _) => (QualityPreset::Low, "software rasterizer"),
                    (GpuKind::Integrated, true) => {
                        (QualityPreset::Minimal, "floor-era integrated GPU")
                    }
                    (GpuKind::Integrated, false) if host.logical_cores <= IGPU_FEW_CORES => {
                        (QualityPreset::Low, "integrated GPU on a small CPU")
                    }
                    (GpuKind::Integrated, false) => (QualityPreset::Medium, "integrated GPU"),
                    (GpuKind::Discrete, true) => (QualityPreset::Low, "floor-era discrete GPU"),
                    (GpuKind::Discrete, false) => (QualityPreset::High, "discrete GPU"),
                    (GpuKind::Unknown, _) => (QualityPreset::Medium, "unknown GPU type"),
                }
            };
            (tier, format!("{why} '{}' ({})", gpu.name, gpu.backend))
        }
    };
    let host_note = format!(
        "{} logical cores, {:.1} GiB",
        host.logical_cores, host.memory_gib
    );
    let constrained = host.logical_cores <= FEW_CORES || host.memory_gib < LOW_MEMORY_GIB;
    let capped = if constrained {
        tier.at_most(QualityPreset::Low)
    } else {
        tier
    };
    let reason = if capped != tier {
        format!(
            "auto: {why}, capped at {} by the host ({host_note})",
            capped.name()
        )
    } else {
        format!("auto: {why}; {host_note}")
    };
    ResolvedPreset {
        tier: capped,
        reason,
    }
}

/// The GPU unit tests resolve `auto` against (`ClientConfig::from_file`).
#[cfg(test)]
pub fn test_discrete_gpu() -> Option<GpuSummary> {
    Some(GpuSummary {
        name: "unit-test GPU".into(),
        backend: "Vulkan".into(),
        kind: GpuKind::Discrete,
        compute: true,
        gl: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::config::graphics::GraphicsSettings;

    fn gpu(kind: GpuKind, compute: bool, gl: bool) -> GpuSummary {
        GpuSummary {
            name: "test".into(),
            backend: "Vulkan".into(),
            kind,
            compute,
            gl,
        }
    }

    fn named(kind: GpuKind, name: &str) -> GpuSummary {
        GpuSummary {
            name: name.into(),
            ..gpu(kind, true, false)
        }
    }

    #[test]
    fn auto_follows_the_gpu_class() {
        let tier = |g: Option<&GpuSummary>| tier_for(g, &HostSummary::UNCONSTRAINED).tier;
        assert_eq!(
            tier(Some(&gpu(GpuKind::Discrete, true, false))),
            QualityPreset::High
        );
        assert_eq!(
            tier(Some(&gpu(GpuKind::Integrated, true, false))),
            QualityPreset::Medium
        );
        assert_eq!(
            tier(Some(&gpu(GpuKind::Software, true, false))),
            QualityPreset::Low
        );
        // a DX10-class card on GL: low whatever wgpu calls it
        assert_eq!(
            tier(Some(&gpu(GpuKind::Discrete, false, true))),
            QualityPreset::Low
        );
        assert_eq!(
            tier(Some(&gpu(GpuKind::Discrete, false, false))),
            QualityPreset::Low
        );
        assert_eq!(tier(None), QualityPreset::Medium);
    }

    #[test]
    fn floor_era_names_are_recognized() {
        for old in [
            "NVIDIA GeForce GTX 660",
            "NVIDIA GeForce GT 640",
            "NVIDIA GeForce GTX 770M",
            "AMD Radeon HD 7850",
            "AMD Radeon R7 260X",
            "Intel(R) HD Graphics 4600",
            "Intel(R) HD Graphics 520",
            "Intel(R) HD Graphics 630",
        ] {
            assert!(is_floor_era_gpu(old), "{old}");
        }
        for current in [
            "NVIDIA GeForce RTX 3060",
            "NVIDIA GeForce GTX 1060 6GB",
            "AMD Radeon RX 6600",
            "AMD Radeon(TM) Graphics",
            "Intel(R) UHD Graphics 630",
            "Intel(R) Iris(R) Xe Graphics",
        ] {
            assert!(!is_floor_era_gpu(current), "{current}");
        }
    }

    #[test]
    fn auto_knows_the_floor_era() {
        let free = HostSummary::UNCONSTRAINED;
        assert_eq!(
            tier_for(
                Some(&named(GpuKind::Discrete, "NVIDIA GeForce GTX 660")),
                &free
            )
            .tier,
            QualityPreset::Low
        );
        assert_eq!(
            tier_for(
                Some(&named(GpuKind::Integrated, "Intel(R) HD Graphics 530")),
                &free
            )
            .tier,
            QualityPreset::Minimal
        );
    }

    #[test]
    fn the_host_caps_auto() {
        let card = named(GpuKind::Discrete, "NVIDIA GeForce RTX 3060");
        let dual_core = HostSummary {
            logical_cores: 2,
            memory_gib: 16.0,
        };
        let four_gib = HostSummary {
            logical_cores: 8,
            memory_gib: 3.9,
        };
        for host in [dual_core, four_gib] {
            let resolved = tier_for(Some(&card), &host);
            assert_eq!(resolved.tier, QualityPreset::Low);
            assert!(resolved.reason.contains("capped"), "{}", resolved.reason);
        }
        // a cap never raises a tier
        let igpu = named(GpuKind::Integrated, "Intel(R) HD Graphics 530");
        assert_eq!(
            tier_for(Some(&igpu), &dual_core).tier,
            QualityPreset::Minimal
        );
        // an integrated GPU on a quad-core without HT
        let quad = HostSummary {
            logical_cores: 4,
            memory_gib: 8.0,
        };
        let current_igpu = named(GpuKind::Integrated, "AMD Radeon(TM) Graphics");
        assert_eq!(
            tier_for(Some(&current_igpu), &quad).tier,
            QualityPreset::Low
        );
        assert_eq!(
            tier_for(Some(&current_igpu), &HostSummary::UNCONSTRAINED).tier,
            QualityPreset::Medium
        );
    }

    /// Every preset layer is valid on its own: it parses, deserializes into
    /// the graphics section, and sets nothing outside `graphics`.
    fn layer(preset: QualityPreset) -> GraphicsSettings {
        let yaml = preset.layer().expect("concrete tiers have a layer");
        let value: serde_yaml::Value = serde_yaml::from_str(yaml).unwrap();
        let top = value.as_mapping().unwrap();
        assert_eq!(top.len(), 1, "{} sets more than `graphics`", preset.name());
        serde_yaml::from_value(top["graphics"].clone()).unwrap()
    }

    #[test]
    fn every_preset_layer_deserializes() {
        for preset in [
            QualityPreset::Minimal,
            QualityPreset::Low,
            QualityPreset::Medium,
            QualityPreset::High,
            QualityPreset::Ultra,
        ] {
            layer(preset);
        }
        assert!(QualityPreset::Auto.layer().is_none());
    }

    /// Higher tiers never see or draw less than lower ones.
    #[test]
    fn the_tiers_are_ordered() {
        let tiers = [
            layer(QualityPreset::Minimal),
            layer(QualityPreset::Low),
            layer(QualityPreset::Medium),
            layer(QualityPreset::High),
            layer(QualityPreset::Ultra),
        ];
        for pair in tiers.windows(2) {
            let (lo, hi) = (&pair[0], &pair[1]);
            assert!(lo.view.view_distance <= hi.view.view_distance);
            assert!(lo.view.fog_end <= hi.view.fog_end);
            assert!(lo.render_scale.factor() <= hi.render_scale.factor());
            let nature = |d: f32| if d == 0.0 { f32::INFINITY } else { d };
            assert!(
                nature(lo.objects.nature_view_distance) <= nature(hi.objects.nature_view_distance)
            );
        }
    }

    /// `high` is what the client looked like before presets existed: its
    /// layer must not move anything away from the built-in defaults.
    #[test]
    fn high_is_the_unpreset_look() {
        let high = layer(QualityPreset::High);
        let defaults = GraphicsSettings::default();
        assert_eq!(high.view, defaults.view);
        assert_eq!(high.msaa.0, defaults.msaa.0);
        assert_eq!(high.msaa.0, 1);
        assert_eq!(high.render_scale.factor(), 1.0);
        assert_eq!(high.objects.nature_view_distance, 0.0);
        assert!(!high.depth_prepass);
    }
}
