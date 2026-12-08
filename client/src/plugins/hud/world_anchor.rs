//! Shared projection for the pooled world-anchored HUD overlays.
//!
//! Idea: a pooled absolute-node overlay follows a world point — each frame it
//! culls anything past a distance cutoff and projects the survivor to viewport
//! pixels. Extracted in #661 (an instance of #635) from the two modules that
//! described themselves as copies of each other and each carried their own
//! `MAX_DISTANCE = 600.0`, so the cutoff is declared once and the projection
//! exists once.
//!
//! **`chat_bubble` is the only caller today.** `hitcount` was the other one and
//! was deliberately reverted to its own projection and its own cutoff, so this
//! module no longer holds a seam between two consumers — it is a helper with
//! one user until a second adopts it. `nameplates` runs the same shape and
//! keeps its own constants: it was never part of the reviewed evidence, and
//! unifying it here would be a change nobody checked. (`quickstate`, a third
//! copy, is gone with its overhead monster HP bar.)
//!
//! [`WorldAnchorRoot`] is shared by all three (nameplates, hit counts, chat
//! bubbles): how a pooled overlay *moves* without re-running UI layout. See
//! its docs.

use bevy::prelude::*;
use bevy::ui::{UiTargetCamera, UiTransform, Val2};

/// Overlays farther than this from the camera are not drawn. **openroad
/// choice**, not a value from the data.
pub const OVERLAY_MAX_DISTANCE: f32 = 600.0;

/// Whether a world anchor is close enough to the camera to be drawn.
///
/// Split out from [`project_world_anchor`] so the cutoff — the half both
/// copies had to agree on — is testable without a rendering camera.
pub fn within_overlay_range(camera_pos: Vec3, world: Vec3) -> bool {
    world.distance(camera_pos) <= OVERLAY_MAX_DISTANCE
}

/// Viewport pixels for a world anchor, or `None` when it is culled by
/// [`within_overlay_range`] or lies outside the camera's view.
pub fn project_world_anchor(
    camera: &Camera,
    camera_transform: &GlobalTransform,
    world: Vec3,
) -> Option<Vec2> {
    if !within_overlay_range(camera_transform.translation(), world) {
        return None;
    }
    camera.world_to_viewport(camera_transform, world).ok()
}

/// The zero-size root a pooled world-anchored overlay hangs under, and the
/// only thing that moves when the projected point does.
///
/// Idea: writing a node's `left`/`top` every frame change-flags its `Node`,
/// and bevy_ui answers a changed `Node` by re-syncing it into Taffy and
/// re-running the layout of its whole UI root (the quick-party board measured
/// 1.88 ms/frame of `ui_layout_system` from exactly that, see
/// `quick_party.rs`). A moving camera moved every label on every frame, so
/// the overlays paid that cost all the time. A `UiTransform`, by contrast, is
/// applied after layout, in the geometry pass bevy_ui already runs every
/// frame, and never marks anything dirty. So the overlay's own node keeps its
/// layout (and its percent offset anchoring the bottom-centre) under this
/// root, laid out once, and the root is moved by its `UiTransform`
/// translation alone.
#[derive(Component)]
#[require(Node = anchor_root_node(), UiTransform, Pickable = Pickable::IGNORE)]
pub struct WorldAnchorRoot;

fn anchor_root_node() -> Node {
    Node {
        position_type: PositionType::Absolute,
        ..default()
    }
}

/// Spawns a [`WorldAnchorRoot`] targeting `camera`; the overlay is spawned as
/// its child.
pub fn spawn_world_anchor_root(commands: &mut Commands, camera: Entity) -> Entity {
    commands
        .spawn((WorldAnchorRoot, UiTargetCamera(camera)))
        .id()
}

/// Moves a UI node by `px` logical pixels from where layout put it, through
/// its `UiTransform`, writing only on a change so a still camera leaves it
/// untouched. For a [`WorldAnchorRoot`] that is the projected viewport point;
/// the minimap moves its tiles and markers the same way, inside its viewport.
pub fn move_ui_node(transform: &mut Mut<UiTransform>, px: Vec2) {
    let translation = Val2::px(px.x, px.y);
    if transform.translation != translation {
        transform.translation = translation;
    }
}

#[cfg(test)]
mod test {
    use super::*;

    /// The cutoff both modules duplicated: 600 units, and the boundary itself
    /// still draws. `hitcount` and `chat_bubble` each declared this separately,
    /// so a change to one silently desynced the overlay pair (#661).
    #[test]
    fn the_cutoff_is_declared_once_and_includes_its_boundary() {
        assert_eq!(OVERLAY_MAX_DISTANCE, 600.0);
        let eye = Vec3::new(10.0, 20.0, 30.0);
        assert!(within_overlay_range(eye, eye));
        assert!(within_overlay_range(
            eye,
            eye + Vec3::X * OVERLAY_MAX_DISTANCE
        ));
        assert!(!within_overlay_range(
            eye,
            eye + Vec3::X * (OVERLAY_MAX_DISTANCE + 0.1)
        ));
        // measured in 3d, not on the ground plane
        assert!(!within_overlay_range(eye, eye + Vec3::Y * 601.0));
    }

    /// Moving a root by [`move_ui_node`] puts the overlay's bottom-centre on
    /// the projected point through Bevy's own layout and transform passes, and
    /// never change-flags a `Node`, which is what would re-run the layout.
    #[test]
    fn a_moved_anchor_carries_its_overlay_without_touching_any_node() {
        use bevy::camera::{ComputedCameraValues, RenderTargetInfo, Viewport};
        use bevy::ui::UiGlobalTransform;

        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            bevy::image::ImagePlugin::default(),
            bevy::transform::TransformPlugin,
            bevy::camera::visibility::VisibilityPlugin,
            bevy::text::TextPlugin,
            bevy::window::WindowPlugin {
                primary_window: None,
                exit_condition: bevy::window::ExitCondition::DontExit,
                ..default()
            },
            bevy::input::InputPlugin,
            bevy::picking::DefaultPickingPlugins,
            bevy::ui::UiPlugin,
        ));
        app.init_asset::<bevy::image::TextureAtlasLayout>()
            .init_asset::<Mesh>()
            .init_asset::<bevy::mesh::skinning::SkinnedMeshInverseBindposes>();
        let camera = app
            .world_mut()
            .spawn((
                Camera2d,
                Camera {
                    computed: ComputedCameraValues {
                        target_info: Some(RenderTargetInfo {
                            physical_size: UVec2::new(800, 600),
                            scale_factor: 1.0,
                        }),
                        ..default()
                    },
                    viewport: Some(Viewport {
                        physical_size: UVec2::new(800, 600),
                        ..default()
                    }),
                    ..default()
                },
            ))
            .id();

        let mut commands = app.world_mut().commands();
        let root = spawn_world_anchor_root(&mut commands, camera);
        // laid out like the pooled overlays: a 20x10 node anchored by its
        // bottom-centre
        let overlay = commands
            .spawn((
                Node {
                    position_type: PositionType::Absolute,
                    width: Val::Px(20.0),
                    height: Val::Px(10.0),
                    ..default()
                },
                UiTransform::from_translation(Val2::new(Val::Percent(-50.0), Val::Percent(-100.0))),
                ChildOf(root),
            ))
            .id();
        app.world_mut().flush();
        app.update();

        let node_ticks = |app: &App| {
            [root, overlay].map(|entity| {
                app.world()
                    .entity(entity)
                    .get_ref::<Node>()
                    .expect("a node")
                    .last_changed()
            })
        };
        let before = node_ticks(&app);

        let mut transform = app
            .world_mut()
            .get_mut::<UiTransform>(root)
            .expect("the root's transform");
        move_ui_node(&mut transform, Vec2::new(100.0, 200.0));
        app.update();

        assert_eq!(node_ticks(&app), before, "no Node was written");
        // the overlay's centre: half its width left of the point, half its
        // height above it, so its bottom-centre sits on (100, 200)
        let centre = app
            .world()
            .get::<UiGlobalTransform>(overlay)
            .expect("laid out")
            .translation;
        assert_eq!(centre, Vec2::new(100.0, 195.0));
    }

    /// Culling happens before projection, so a far anchor is `None` whatever
    /// the camera would have done with it — that ordering is what let both
    /// copies skip the `world_to_viewport` call entirely.
    #[test]
    fn a_culled_anchor_never_reaches_the_camera() {
        let camera = Camera::default();
        let transform = GlobalTransform::from_translation(Vec3::ZERO);
        assert_eq!(
            project_world_anchor(&camera, &transform, Vec3::X * 601.0),
            None
        );
    }
}
