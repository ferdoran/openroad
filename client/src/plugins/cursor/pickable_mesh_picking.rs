//! Mesh picking that only ever looks at `Pickable` meshes.
//!
//! Idea: Bevy's `MeshPickingPlugin` casts each pointer ray with `MeshRayCast`,
//! which first tests the ray against the AABB of *every* mesh entity in the
//! world and only afterwards applies the `require_markers` filter. With the
//! streamed terrain and map objects that is tens of thousands of AABB tests
//! every frame, to find the few dozen character meshes and hit proxies that can
//! be picked at all: ~0.25 ms of CPU per frame in the 2026-10-05 game trace
//! (`ray culling` plus its parallel AABB pass), more on an old dual-core.
//!
//! This backend is Bevy 0.19's `update_hits` (`bevy_picking`
//! `mesh_picking/mod.rs`, MIT/Apache-2.0) with the candidate set narrowed to
//! `Pickable` meshes *before* the AABB test. Everything else is kept as it was
//! configured before: only cameras marked `MeshPickingCamera`, hidden meshes
//! included (the entity-select hit proxies are deliberately `Hidden`), render
//! layers matched, `should_block_lower` hits hiding what lies behind them, and
//! hits reported nearest first. `Hovered` bubbling and every pointer observer
//! keep working unchanged.

use bevy::camera::primitives::Aabb;
use bevy::camera::visibility::RenderLayers;
use bevy::math::bounding::Aabb3d;
use bevy::math::{Affine3A, FloatOrd};
use bevy::mesh::{Indices, PrimitiveTopology, VertexAttributeValues};
use bevy::picking::backend::ray::RayMap;
use bevy::picking::backend::{HitData, PointerHits};
use bevy::picking::mesh_picking::ray_cast::{
    ray_aabb_intersection_3d, ray_mesh_intersection, Backfaces, RayCastBackfaces, RayMeshHit,
};
use bevy::picking::mesh_picking::MeshPickingCamera;
use bevy::picking::PickingSystems;
use bevy::prelude::*;

pub struct PickableMeshPickingPlugin;

impl Plugin for PickableMeshPickingPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(PreUpdate, update_hits.in_set(PickingSystems::Backend));
    }
}

type Candidate<'a> = (
    Entity,
    &'a Aabb,
    &'a GlobalTransform,
    &'a Mesh3d,
    &'a Pickable,
    Option<&'a RenderLayers>,
    Has<RayCastBackfaces>,
);

fn update_hits(
    ray_map: Res<RayMap>,
    cameras: Query<(&Camera, Option<&RenderLayers>), With<MeshPickingCamera>>,
    candidates: Query<Candidate>,
    meshes: Res<Assets<Mesh>>,
    mut culled: Local<Vec<(FloatOrd, Entity)>>,
    mut writer: MessageWriter<PointerHits>,
) {
    for (&ray_id, &ray) in ray_map.iter() {
        let Ok((camera, camera_layers)) = cameras.get(ray_id.camera) else {
            continue;
        };
        let camera_layers = camera_layers.cloned().unwrap_or_default();

        // AABB pass over the pickable meshes only, nearest first
        culled.clear();
        for (entity, aabb, transform, _, pickable, layers, _) in &candidates {
            // entities without render layers are on the default layer 0
            let layer_match = match layers {
                Some(layers) => camera_layers.intersects(layers),
                None => camera_layers.intersects(&RenderLayers::default()),
            };
            if !pickable.is_hoverable || !layer_match {
                continue;
            }
            if let Some(distance) = ray_aabb_intersection_3d(
                ray,
                &Aabb3d::new(aabb.center, aabb.half_extents),
                &transform.affine(),
            ) {
                culled.push((FloatOrd(distance), entity));
            }
        }
        culled.sort_by_key(|(near, _)| *near);

        // Triangle pass. Sorted by AABB entry, so once an AABB starts past the
        // nearest blocking hit nothing after it can be nearer.
        let mut nearest_blocking = FloatOrd(f32::INFINITY);
        let mut hits: Vec<(FloatOrd, Entity, RayMeshHit)> = Vec::new();
        for &(aabb_near, entity) in culled.iter() {
            if aabb_near > nearest_blocking {
                break;
            }
            let Ok((_, _, transform, mesh, pickable, _, backfaces)) = candidates.get(entity) else {
                continue;
            };
            let Some(mesh) = meshes.get(&mesh.0) else {
                continue;
            };
            let cull = if backfaces {
                Backfaces::Include
            } else {
                Backfaces::Cull
            };
            let Some(hit) = intersect_mesh(mesh, &transform.affine(), ray, cull) else {
                continue;
            };
            let distance = FloatOrd(hit.distance);
            if pickable.should_block_lower && distance < nearest_blocking {
                nearest_blocking = distance;
            }
            hits.push((distance, entity, hit));
        }
        hits.retain(|(distance, _, _)| *distance <= nearest_blocking);
        hits.sort_by_key(|(distance, _, _)| *distance);

        let picks: Vec<(Entity, HitData)> = hits
            .into_iter()
            .map(|(_, entity, hit)| {
                let data = HitData::new(
                    ray_id.camera,
                    hit.distance,
                    Some(hit.point),
                    Some(hit.normal),
                );
                (entity, data)
            })
            .collect();
        if !picks.is_empty() {
            writer.write(PointerHits::new(ray_id.pointer, picks, camera.order as f32));
        }
    }
}

/// `bevy_picking`'s crate-private `ray_intersection_over_mesh`: the nearest
/// triangle hit of a triangle-list mesh, through the public
/// `ray_mesh_intersection`.
fn intersect_mesh(
    mesh: &Mesh,
    transform: &Affine3A,
    ray: Ray3d,
    cull: Backfaces,
) -> Option<RayMeshHit> {
    if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
        return None;
    }
    let positions = mesh
        .try_attribute(Mesh::ATTRIBUTE_POSITION)
        .ok()?
        .as_float3()?;
    let normals = mesh
        .try_attribute(Mesh::ATTRIBUTE_NORMAL)
        .ok()
        .and_then(|normals| normals.as_float3());
    let uvs = mesh
        .try_attribute(Mesh::ATTRIBUTE_UV_0)
        .ok()
        .and_then(|uvs| match uvs {
            VertexAttributeValues::Float32x2(uvs) => Some(uvs.as_slice()),
            _ => None,
        });
    match mesh.try_indices().ok() {
        Some(Indices::U16(indices)) => {
            ray_mesh_intersection(ray, transform, positions, normals, Some(indices), uvs, cull)
        }
        Some(Indices::U32(indices)) => {
            ray_mesh_intersection(ray, transform, positions, normals, Some(indices), uvs, cull)
        }
        None => ray_mesh_intersection::<u32>(ray, transform, positions, normals, None, uvs, cull),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    use bevy::picking::backend::ray::RayId;
    use bevy::picking::pointer::PointerId;

    /// A camera marked for mesh picking, a ray straight down -Z from z = 10,
    /// and a unit cube at the origin.
    fn world_with_cube(pickable: Option<Pickable>) -> (World, Entity) {
        let mut world = World::new();
        world.init_resource::<Messages<PointerHits>>();
        let mut meshes = Assets::<Mesh>::default();
        let cube = meshes.add(Cuboid::new(1.0, 1.0, 1.0));
        world.insert_resource(meshes);
        let camera = world.spawn((Camera::default(), MeshPickingCamera)).id();
        let mut target = world.spawn((
            Mesh3d(cube),
            Aabb::from_min_max(Vec3::splat(-0.5), Vec3::splat(0.5)),
            GlobalTransform::IDENTITY,
        ));
        if let Some(pickable) = pickable {
            target.insert(pickable);
        }
        let target = target.id();
        let mut ray_map = RayMap::default();
        ray_map.map.insert(
            RayId::new(camera, PointerId::Mouse),
            Ray3d::new(Vec3::new(0.0, 0.0, 10.0), Dir3::NEG_Z),
        );
        world.insert_resource(ray_map);
        (world, target)
    }

    fn hits(world: &mut World) -> Vec<Entity> {
        world.run_system_once(update_hits).unwrap();
        world
            .resource_mut::<Messages<PointerHits>>()
            .drain()
            .flat_map(|hits| hits.picks.into_iter().map(|(entity, _)| entity))
            .collect()
    }

    #[test]
    fn a_pickable_mesh_under_the_ray_is_hit() {
        let (mut world, target) = world_with_cube(Some(Pickable::default()));
        assert_eq!(hits(&mut world), vec![target]);
    }

    #[test]
    fn meshes_without_the_marker_are_never_tested() {
        let (mut world, _) = world_with_cube(None);
        assert!(hits(&mut world).is_empty());
    }
}
