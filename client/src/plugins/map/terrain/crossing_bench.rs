//! Headless measurement of the region-crossing frame cost on the unload side.
//!
//! The idea: no SRO data is needed to see what tearing regions down costs,
//! only regions shaped like real ones. This builds a fully streamed 11x11
//! window (the default load ring of 4 plus the one-ring unload hysteresis)
//! of synthetic region subtrees — ground group, LOD siblings, 36 blocks,
//! some water and foliage, and map objects with mesh-part children — then
//! runs the real streaming systems while a camera walks east across region
//! lines, and prints the wall time of every frame.
//!
//! It measures the ECS side only (despawn, hierarchy, transform propagation,
//! the streaming systems). The render world's share of a despawn is not in
//! it, so live numbers are higher; what it is for is comparing two versions
//! of the streaming code on identical input.
//!
//! Run it with
//! `cargo test -p client --release crossing_bench -- --ignored --nocapture`.

use std::time::{Duration, Instant};

use super::*;
use crate::plugins::map::objects::rearm_object_passes_on_region_unload;
use crate::plugins::map::view_range::ViewRange;

/// Map objects per synthetic region. The 2026-10-07 Jangan capture read
/// ~4,800 map objects over 81 regions (~60 each, `docs/perf-remote.md`),
/// but towns hold several hundred; this is a busy region, the case that
/// hitches.
const OBJECTS_PER_REGION: usize = 250;
/// Mesh-part children per map object (a typical prop has a few `.bms` parts).
const PARTS_PER_OBJECT: usize = 3;
/// Frames recorded after each region-line crossing.
const FRAMES_PER_CROSSING: usize = 30;
/// Camera start region.
const START: i32 = 50;

#[derive(Component)]
struct SyntheticPart;

fn spawn_region(world: &mut World, x: i32, z: i32) {
    let root = world
        .spawn((
            Terrain(TerrainId::from_x_z(x as u8, z as u8)),
            TerrainObjectData(Handle::default()),
            Transform::from_xyz(x as f32 * -REGION_SIZE, 0.0, z as f32 * REGION_SIZE),
            Visibility::default(),
            Name::from(format!("Region {x}/{z}")),
        ))
        .id();
    for _ in 0..2 {
        world.spawn((ChildOf(root), Transform::default(), Visibility::default()));
    }
    let group = world
        .spawn((ChildOf(root), Transform::default(), Visibility::default()))
        .id();
    for b in 0..36 {
        let block = world
            .spawn((
                ChildOf(group),
                Transform::from_xyz((b % 6) as f32 * 320.0, 0.0, (b / 6) as f32 * 320.0),
                Visibility::default(),
            ))
            .id();
        if b % 4 == 0 {
            world.spawn((ChildOf(block), Transform::default(), Visibility::default()));
        }
        if b % 2 == 0 {
            world.spawn((ChildOf(block), Transform::default(), Visibility::default()));
        }
    }
    for o in 0..OBJECTS_PER_REGION {
        let object = world
            .spawn((
                ChildOf(root),
                Transform::from_xyz((o % 20) as f32 * 90.0, 0.0, (o / 20) as f32 * 90.0),
                Visibility::default(),
                Name::from("Resource"),
            ))
            .id();
        for _ in 0..PARTS_PER_OBJECT {
            world.spawn((
                ChildOf(object),
                Transform::default(),
                Visibility::default(),
                SyntheticPart,
            ));
        }
    }
}

fn camera_at(region_x: i32) -> Vec3 {
    Vec3::new(
        -(region_x as f32 + 0.5) * REGION_SIZE,
        100.0,
        (START as f32 + 0.5) * REGION_SIZE,
    )
}

fn build_app() -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        bevy::transform::TransformPlugin,
    ))
    .init_asset::<JMXVMFO>()
    .init_asset::<JMXVMAPM>()
    .init_asset::<JMXVMAPT>()
    .init_asset::<JMXVMAPO2>()
    .init_asset::<JMXVNVM>()
    .init_resource::<ViewRange>()
    .insert_resource(WorldOrigin::default())
    .add_systems(Update, streaming_systems());

    let width = 256usize;
    let map_info = JMXVMFO {
        signature: String::new(),
        map_width: width,
        map_height: width,
        short0: 0,
        short1: 0,
        short2: 0,
        short3: 0,
        raw_region_data: Vec::new(),
        region_data: vec![true; width * width],
    };
    let map_info = app
        .world_mut()
        .resource_mut::<Assets<JMXVMFO>>()
        .add(map_info);
    app.insert_resource(MapsAssets {
        map_info,
        object_index: Handle::default(),
        environment_info: Handle::default(),
        cloud_layer_1: Handle::default(),
        cloud_layer_2: Handle::default(),
    });

    let ring = app.world().resource::<ViewRange>().load_ring + UNLOAD_HYSTERESIS;
    for x in START - ring..=START + ring {
        for z in START - ring..=START + ring {
            spawn_region(app.world_mut(), x, z);
        }
    }
    app.world_mut().spawn((
        Camera3d::default(),
        Transform::from_translation(camera_at(START)),
    ));
    app
}

/// The streaming systems the crossing exercises, in `MapPlugin`'s order.
fn streaming_systems() -> impl IntoScheduleConfigs<bevy::ecs::system::ScheduleSystem, ()> {
    (
        load_terrain_dynamically,
        rearm_object_passes_on_region_unload,
        drain_unloading_regions,
    )
        .chain()
}

fn timed_update(app: &mut App) -> Duration {
    let start = Instant::now();
    app.update();
    start.elapsed()
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

#[test]
#[ignore = "measurement, run on demand with --ignored --nocapture"]
fn crossing_bench() {
    let mut app = build_app();
    for _ in 0..20 {
        app.update();
    }
    let parts = |app: &mut App| {
        app.world_mut()
            .query_filtered::<(), With<SyntheticPart>>()
            .iter(app.world())
            .count()
    };
    let idle: Vec<Duration> = (0..30).map(|_| timed_update(&mut app)).collect();
    let idle_avg = idle.iter().sum::<Duration>() / idle.len() as u32;
    println!(
        "entities {}, idle frame avg {:.2} ms",
        app.world().entities().len(),
        ms(idle_avg)
    );

    for crossing in 1..=3 {
        let before = parts(&mut app);
        let mut camera = app
            .world_mut()
            .query_filtered::<&mut Transform, With<Camera3d>>();
        camera.single_mut(app.world_mut()).unwrap().translation =
            camera_at(START + crossing) + Vec3::X * (REGION_SIZE / 2.0 - 1.0);
        // keep walking: the streamer only re-evaluates on a camera move
        let frames: Vec<Duration> = (0..FRAMES_PER_CROSSING)
            .map(|_| {
                camera.single_mut(app.world_mut()).unwrap().translation.x -= 1.0;
                timed_update(&mut app)
            })
            .collect();
        let max = frames.iter().max().unwrap();
        let busy = frames
            .iter()
            .filter(|f| **f > idle_avg * 2 + Duration::from_micros(200))
            .count();
        println!(
            "crossing {crossing}: worst frame {:.2} ms, frames over 2x idle {busy}, \
             total {:.2} ms, mesh parts {before} -> {}",
            ms(*max),
            ms(frames.iter().sum()),
            parts(&mut app),
        );
        println!(
            "  per frame ms: {}",
            frames
                .iter()
                .map(|f| format!("{:.1}", ms(*f)))
                .collect::<Vec<_>>()
                .join(" ")
        );
    }
}
