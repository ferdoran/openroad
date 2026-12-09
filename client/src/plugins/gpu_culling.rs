//! GPU-only frustum culling for the static world (`graphics.gpu_only_culling`).
//!
//! Idea: on a GPU that runs Bevy's GPU culling, every mesh is culled twice
//! per view each frame. The CPU tests its bounds against the frustum
//! (`check_visibility`) and its distance against its `VisibilityRange`
//! (`check_visibility_ranges`), and then the mesh preprocessing compute pass
//! tests the same frustum and the same ranges again on the GPU, where the
//! indirect draws are built. For the static world (terrain groups, foliage,
//! map-object parts) the CPU half buys nothing: those draws sit in Bevy's
//! retained bins whether or not they are in view. Bevy's `NoCpuCulling` drops
//! that half per entity: such a mesh's `ViewVisibility` simply follows its
//! `InheritedVisibility`, which only changes when the fog cull or a region
//! hides it, so a turning camera costs the CPU nothing for it.
//!
//! Only where GPU culling actually runs: without it (`GpuPreprocessingMode`
//! below `Culling`, e.g. DX12, GL) `NoCpuCulling` would draw everything loaded.
//! The render world reports the mode once it knows it ([`GpuCullingSupport`]).
//!
//! What stays CPU-culled: skinned meshes, everything under an
//! `AnimationPlayer` (the off-screen animation gate in `animation_culling`
//! reads those meshes' `ViewVisibility`, which `NoCpuCulling` would pin to
//! "visible"), and the hand-rolled terrain draw path, which queues from the
//! CPU-culled visible lists.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use bevy::animation::AnimationPlayer;
use bevy::camera::visibility::NoCpuCulling;
use bevy::mesh::skinning::SkinnedMesh;
use bevy::prelude::*;
use bevy::render::batching::gpu_preprocessing::{GpuPreprocessingMode, GpuPreprocessingSupport};
use bevy::render::{Render, RenderApp};

use crate::assets::m::block_splat_material::TerrainGroundTextures;
use crate::assets::o2::MapObject;
use crate::plugins::map::terrain::TerrainGround;

/// Whether the render world's GPU preprocessing culls (written by the render
/// world, read by the main world).
#[derive(Resource, Clone, Default)]
pub struct GpuCullingSupport(Arc<AtomicBool>);

impl GpuCullingSupport {
    pub fn culls(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

fn report_gpu_culling_support(
    support: Option<Res<GpuPreprocessingSupport>>,
    shared: Res<GpuCullingSupport>,
) {
    let culls = support.is_some_and(|support| {
        support.min(GpuPreprocessingMode::Culling) == GpuPreprocessingMode::Culling
    });
    shared.0.store(culls, Ordering::Relaxed);
}

/// A mesh of the static world: a terrain group, or a mesh part (foliage
/// included) under one, or under a map object, with no animation rig on the
/// way up.
fn is_static_world_mesh(
    entity: Entity,
    parents: &Query<&ChildOf>,
    statics: &Query<(), Or<(With<MapObject>, With<TerrainGround>)>>,
    rigs: &Query<(), With<AnimationPlayer>>,
) -> bool {
    let mut is_static = false;
    for ancestor in std::iter::once(entity).chain(parents.iter_ancestors(entity)) {
        if rigs.contains(ancestor) {
            return false;
        }
        is_static |= statics.contains(ancestor);
    }
    is_static
}

/// Opts new static-world meshes out of CPU culling.
#[allow(clippy::type_complexity)]
pub fn opt_static_meshes_out_of_cpu_culling(
    mut commands: Commands,
    config: Option<Res<crate::plugins::config::ClientConfig>>,
    support: Res<GpuCullingSupport>,
    added: Query<
        Entity,
        (
            Added<Mesh3d>,
            Without<SkinnedMesh>,
            Without<NoCpuCulling>,
            Without<TerrainGroundTextures>,
        ),
    >,
    parents: Query<&ChildOf>,
    statics: Query<(), Or<(With<MapObject>, With<TerrainGround>)>>,
    rigs: Query<(), With<AnimationPlayer>>,
) {
    if added.is_empty()
        || !config.is_some_and(|config| config.graphics.gpu_only_culling)
        || !support.culls()
    {
        return;
    }
    for entity in &added {
        if is_static_world_mesh(entity, &parents, &statics, &rigs) {
            commands.entity(entity).insert(NoCpuCulling);
        }
    }
}

pub struct GpuCullingPlugin;

impl Plugin for GpuCullingPlugin {
    fn build(&self, app: &mut App) {
        let support = GpuCullingSupport::default();
        app.insert_resource(support.clone())
            .add_systems(PostUpdate, opt_static_meshes_out_of_cpu_culling);
        if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
            render_app
                .insert_resource(support)
                .add_systems(Render, report_gpu_culling_support);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;

    fn world() -> World {
        let mut world = World::new();
        let mut config = crate::plugins::config::tests::example_config();
        config.graphics.gpu_only_culling = true;
        world.insert_resource(config);
        world.insert_resource(GpuCullingSupport(Arc::new(AtomicBool::new(true))));
        world
    }

    fn map_object() -> MapObject {
        MapObject {
            id: 0,
            position: Vec3::ZERO,
            is_static: true,
            yaw: 0.0,
            uid: 0,
            short_0: 0,
            is_big: false,
            is_struct: false,
            region_id: 0,
        }
    }

    #[test]
    fn static_parts_opt_out_and_rigs_stay_cpu_culled() {
        let mut world = world();
        let object = world.spawn(map_object()).id();
        let part = world.spawn((Mesh3d::default(), ChildOf(object))).id();
        let rig = world
            .spawn((AnimationPlayer::default(), ChildOf(object)))
            .id();
        let rigged_part = world.spawn((Mesh3d::default(), ChildOf(rig))).id();
        let loose = world.spawn(Mesh3d::default()).id();
        world
            .run_system_once(opt_static_meshes_out_of_cpu_culling)
            .expect("runs");
        assert!(world.get::<NoCpuCulling>(part).is_some());
        assert!(world.get::<NoCpuCulling>(rigged_part).is_none());
        assert!(world.get::<NoCpuCulling>(loose).is_none());
    }

    #[test]
    fn nothing_opts_out_where_the_gpu_does_not_cull() {
        let mut world = world();
        world.insert_resource(GpuCullingSupport::default());
        let ground = world.spawn((Mesh3d::default(), TerrainGround)).id();
        world
            .run_system_once(opt_static_meshes_out_of_cpu_culling)
            .expect("runs");
        assert!(world.get::<NoCpuCulling>(ground).is_none());
    }
}
