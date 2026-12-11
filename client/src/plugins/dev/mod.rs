use bevy::app::App;
use bevy::dev_tools::fps_overlay::FpsOverlayPlugin;
use bevy::pbr::wireframe::WireframeConfig;
use bevy::prelude::*;
use bevy::ui::UiTargetCamera;
// use bevy_prototype_debug_lines::DebugLinesPlugin;
use crate::plugins::config::ClientConfig;
use crate::AppMode;

use crate::plugins::dev::fps_graph::FpsGraphPlugin;
use crate::plugins::dev::glass_ball::GlassballPlugin;
use crate::plugins::dev::lighting::LightingPlugin;
use crate::plugins::dev::player_config::PlayerConfigPlugin;
use crate::plugins::dev::render_debug::{RenderControlsInspectorPlugin, RenderControlsPlugin};
use crate::plugins::dev::teleport::TeleportPlugin;

pub mod aabb_lines;
pub mod glass_ball;
pub mod lighting;
pub mod navmesh_lines;
pub mod world_inspector;
// pub: `map::objects::cull_fogged_objects` reads `RenderDebugSettings` to
// stand down while the panel's render_objects toggle owns wrapper visibility
mod auto_screenshot;
/// `openroad/build_info`, the client's own answer to "which build is this".
/// Registered from `main.rs` with the measurement tier.
pub mod build_info;
mod cos_spawner;
mod fps_graph;
mod gm_commands;
mod player_config;
pub mod render_debug;
mod teleport;

#[derive(Resource)]
pub struct DevConfig {
    show_aabb: bool,
}

impl Default for DevConfig {
    fn default() -> Self {
        DevConfig { show_aabb: false }
    }
}

/// Global visibility of the egui dev windows (inspectors, lighting, player
/// config, particle pickers), flipped by the "dev" corner button. Every egui
/// window system is gated on [`dev_windows_visible`].
#[derive(Resource)]
pub struct DevWindowsVisible(pub bool);

impl Default for DevWindowsVisible {
    fn default() -> Self {
        DevWindowsVisible(true)
    }
}

/// Run condition for every egui dev-window system.
pub fn dev_windows_visible(visible: Res<DevWindowsVisible>) -> bool {
    visible.0
}

/// The letters dev tooling claims while it is enabled, and the vanilla
/// shortcut each one would steal (`docs/re/ui/scene-game-hud-composition.md`
/// §6 — the original binds these HUD toggles):
///
/// | key | dev use | vanilla shortcut |
/// |---|---|---|
/// | `Q` | wireframe toggle | Quest |
/// | `E` | AABB lines / light adjust | Party Match |
/// | `T` | light adjust | Auto Potion |
/// | `Y` | *(free today)* | Alchemy |
/// | `U` | nav snapshot / light adjust | Community |
/// | `I` | light adjust | Inventory (bound already) |
///
/// The `I` row is the reason this is not theoretical: the inventory toggle
/// ships today and `dev/lighting.rs` reads the same key in `Update`.
pub const DEV_HOTKEY_COLLISIONS: [KeyCode; 5] = [
    KeyCode::KeyQ,
    KeyCode::KeyE,
    KeyCode::KeyT,
    KeyCode::KeyU,
    KeyCode::KeyI,
];

/// Whether the dev tooling may be registered at all — the key-driven systems
/// **and** the egui windows and the corner button that toggles them.
///
/// It is opt-in via `config.yaml`'s `dev_tools` (the same switch the egui
/// inspectors use, `environment/mod.rs:550-563`), because the hotkeys read
/// bare letters in `Update` with no gate: before this, a plain play session
/// had `Q`/`E`/`T`/`U`/`I` silently claimed by wireframe, AABB lines, light
/// tweaks and the nav snapshot. Gating on `AppMode::DebugMode` would not
/// help — `AppMode` **defaults to `DebugMode`** (`main.rs:45-49`), so every
/// session starts in it.
///
/// The window half used to be ungated, which was the same bug one layer up:
/// `DevWindowsVisible` defaults to `true`, so the GM-command, COS-spawner,
/// teleport, player-config and render-debug panels — and the "dev" button
/// itself — rendered over a normal play session even with `dev_tools: false`.
fn dev_tools_enabled(config: Option<&ClientConfig>) -> bool {
    config.is_some_and(|config| config.dev_tools)
}

pub struct DevPlugin;

impl Plugin for DevPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<DevConfig>()
            .init_resource::<DevWindowsVisible>()
            // NOT in the gated block below: `RenderDebugSettings` is read as a
            // plain `Res<_>` by three shipping culling systems, so gating it on
            // `dev_tools` panicked the client in the shipped default config.
            // See `RenderControlsPlugin` for the full rationale; only the
            // inspector half is dev-only.
            .add_plugins(RenderControlsPlugin)
            // Bevy's own minimal FPS overlay (a plain text node + frame-time
            // graph, no egui). Unconditional and outside the `dev_tools_enabled`
            // gate below on purpose: it's the low-overhead reading used to tell
            // whether the heavier egui inspectors are themselves the frame-time
            // bottleneck, so it has to keep working with `dev_tools: false`.
            // ...except on a GPU without storage buffers (wgpu's GL 3.3
            // backend): the overlay builds its frame-time graph material, which
            // binds one, even with the graph disabled, and that pipeline
            // cannot be created there (the `if` below this chain).
            // .add_plugins(DebugLinesPlugin::with_depth_test(true))
            //
            // `WireframePlugin` and the auto-screenshot harness carry no UI and
            // no hotkey of their own — the `Q` toggle that drives the wireframe
            // is in the gated block below — so they stay unconditional.
            // .add_plugins((
            //     WireframePlugin::default(),
            //     auto_screenshot::AutoScreenshotPlugin,
            // ))
            // Always on: the mode switch (Tab — the way *into* debug mode),
            // which claims no letter a vanilla HUD toggle wants. The dev-window
            // button moved into the gated block: it is chrome for tooling that
            // no longer exists when `dev_tools` is off.
            .add_systems(Update, switch_mode);
        if app
            .world()
            .get_resource::<ClientConfig>()
            .is_none_or(ClientConfig::gpu_has_compute)
        {
            app.add_plugins(FpsOverlayPlugin::default());
        }

        // Everything key-driven or egui-driven: opt-in, so a play session keeps
        // its letters and its screen (see `dev_tools_enabled` and
        // DEV_HOTKEY_COLLISIONS).
        if dev_tools_enabled(app.world().get_resource::<ClientConfig>()) {
            app.add_plugins((
                RenderControlsInspectorPlugin,
                PlayerConfigPlugin,
                TeleportPlugin,
                cos_spawner::CosSpawnerPlugin,
                gm_commands::GmCommandsPlugin,
                FpsGraphPlugin,
            ));
            app.add_systems(Update, (spawn_dev_windows_button, on_dev_windows_button));
            // Both of these are bare-letter hotkey plugins: lighting adjusts
            // on E/T/U/I/P, the glass ball spawns on its own key.
            app.add_plugins((LightingPlugin, GlassballPlugin));
            // app.add_systems(
            //     Update,
            //     (
            // toggle_wireframe,
            // draw_debug_lines_for_aabb,
            // draw_debug_lines_for_nav_mesh,
            // draw_object_nav_meshes,
            // draw_object_global_edges,
            // draw_nav_location,
            // log_nav_diagnostics,
            // warn_when_inside_solid_ground,
            // dump_nav_snapshot,
            // draw_nav_cursor_hit,
            // ),
            // );
        }
    }
}

/// The "dev" corner button toggling [`DevWindowsVisible`].
#[derive(Component)]
struct DevWindowsButton;
#[derive(Component)]
struct DevWindowsButtonLabel;

/// Spawn the toggle button once the persistent 2d UI camera exists (it is
/// created in `OnEnter(GameState::Loading)`, so polling instead of a startup
/// hook).
fn spawn_dev_windows_button(
    mut commands: Commands,
    existing: Query<(), With<DevWindowsButton>>,
    cam_query: Query<Entity, With<Camera2d>>,
) {
    if !existing.is_empty() {
        return;
    }
    let Some(camera) = cam_query.iter().next() else {
        return;
    };
    commands
        .spawn((
            DevWindowsButton,
            Name::from("Dev Windows Toggle"),
            // `Pressed` is inserted by the widget on pointer-down, which is when
            // the toggle fires (see `on_dev_windows_button`).
            bevy::ui_widgets::Button,
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(8.0),
                right: Val::Px(8.0),
                width: Val::Px(36.0),
                height: Val::Px(22.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                border_radius: BorderRadius::all(Val::Px(4.0)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.55)),
            // above the HUD (50), below the loading overlay (200)
            GlobalZIndex(150),
            UiTargetCamera(camera),
        ))
        .with_children(|parent| {
            parent.spawn((
                DevWindowsButtonLabel,
                Text::new("dev"),
                TextFont {
                    font_size: FontSize::Px(12.0),
                    ..default()
                },
                TextColor(Color::WHITE),
                Pickable::IGNORE,
            ));
        });
}

/// Flip the visibility on click; dim the label while the windows are hidden.
fn on_dev_windows_button(
    pressed: Query<(), (Added<bevy::ui::Pressed>, With<DevWindowsButton>)>,
    mut visible: ResMut<DevWindowsVisible>,
    mut labels: Query<&mut TextColor, With<DevWindowsButtonLabel>>,
) {
    for () in pressed.iter() {
        visible.0 = !visible.0;
        for mut color in labels.iter_mut() {
            color.0 = if visible.0 {
                Color::WHITE
            } else {
                Color::srgb(0.5, 0.5, 0.5)
            };
        }
    }
}

pub(crate) fn toggle_wireframe(
    keys: Res<ButtonInput<KeyCode>>,
    mut wireframe_config: ResMut<WireframeConfig>,
) {
    if keys.just_released(KeyCode::KeyQ) {
        wireframe_config.global = !wireframe_config.global;
        info!("Toggled Wireframe: {}", wireframe_config.global);
    }
}

fn switch_mode(
    app_mode: Res<State<AppMode>>,
    mut next_app_mode: ResMut<NextState<AppMode>>,
    keys: Res<ButtonInput<KeyCode>>,
) {
    if keys.just_pressed(KeyCode::Tab) {
        if *app_mode.get() == AppMode::PlayMode {
            next_app_mode.set(AppMode::DebugMode)
        } else {
            next_app_mode.set(AppMode::PlayMode)
        };
    }
}

#[cfg(test)]
mod test {
    use super::*;

    /// The key-driven dev systems must be opt-in: they read bare letters in
    /// `Update`, and five of them are vanilla HUD shortcuts
    /// (`docs/re/ui/scene-game-hud-composition.md` §6). Gating on
    /// `AppMode::DebugMode` would be a no-op — `AppMode` defaults to
    /// `DebugMode` — so the gate is `config.yaml`'s `dev_tools`. The egui
    /// windows and the "dev" button ride the same gate: `DevWindowsVisible`
    /// defaults to `true`, so an ungated window shows in a play session.
    #[test]
    fn dev_tools_are_off_without_the_dev_tools_config() {
        assert!(!dev_tools_enabled(None));
    }

    /// The collision list must keep naming the keys the HUD wants back, so a
    /// future dev binding on one of them is a conscious choice.
    #[test]
    fn the_collision_list_names_the_vanilla_shortcut_letters() {
        for key in [
            KeyCode::KeyQ,
            KeyCode::KeyE,
            KeyCode::KeyT,
            KeyCode::KeyU,
            KeyCode::KeyI,
        ] {
            assert!(DEV_HOTKEY_COLLISIONS.contains(&key), "{key:?}");
        }
        // Tab (the mode switch) stays ungated and must not be in the list
        assert!(!DEV_HOTKEY_COLLISIONS.contains(&KeyCode::Tab));
    }

    /// Resources defined under `plugins/dev/` that [`DevPlugin`] registers
    /// *outside* the `dev_tools` gate, and that shipping code may therefore
    /// read as a plain `Res<_>`. Every other dev-defined resource exists only
    /// with `dev_tools: true`.
    ///
    /// Adding a name here is a claim that the resource is registered with
    /// `dev_tools: false`: add a matching `contains_resource` line to
    /// [`ungated_dev_resources_exist_in_the_shipped_config`], which checks it.
    const UNGATED_DEV_RESOURCES: [&str; 3] =
        ["DevConfig", "DevWindowsVisible", "RenderDebugSettings"];

    /// The other half of the allowlist above: with `config.example.yaml` as it
    /// ships (`dev_tools: false`), `DevPlugin` must still register every
    /// resource on the allowlist. Without this, the list could name a resource
    /// that has quietly moved behind the gate, and the source scan below would
    /// wave its shipping readers through.
    #[test]
    fn ungated_dev_resources_exist_in_the_shipped_config() {
        let example = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../config.example")
            .to_str()
            .expect("the example path is utf-8")
            .to_string();
        let config = ClientConfig::from_file(&example).expect("config.example.yaml loads");
        assert!(
            !config.dev_tools,
            "config.example.yaml must ship with dev_tools: false"
        );

        let mut app = App::new();
        // What `FpsOverlayPlugin` (also ungated) needs to build headless.
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<bevy::shader::Shader>();
        app.insert_resource(config);
        app.add_plugins(DevPlugin);
        let world = app.world();
        assert!(world.contains_resource::<DevConfig>());
        assert!(world.contains_resource::<DevWindowsVisible>());
        assert!(world.contains_resource::<render_debug::RenderDebugSettings>());
    }

    /// Shipping code must not need a resource that only the `dev_tools` half
    /// of [`DevPlugin`] registers.
    ///
    /// Bevy does not skip a system whose `Res`/`ResMut` is missing: parameter
    /// validation fails and the schedule panics, so one such read kills the
    /// shipped default config on the first frame. That is exactly how
    /// `RenderDebugSettings` crashed the client while it lived behind the gate
    /// (see `RenderControlsPlugin`). `make ci` never starts the app, so this
    /// guards it at the source level instead:
    ///
    /// 1. every `#[derive(.. Resource ..)]` type defined under `plugins/dev/`
    ///    that is not on [`UNGATED_DEV_RESOURCES`] is dev-only;
    /// 2. no file outside `plugins/dev/` may read a dev-only resource in a
    ///    form that panics when it is absent: `Res<T>`, `ResMut<T>`,
    ///    `.resource::<T>()`, `.resource_mut::<T>()` or the
    ///    `resource_changed::<T>` run condition.
    ///
    /// `Option<Res<T>>` is the sanctioned way for shipping code to peek at a
    /// dev-only resource and is allowed. The fix for a failure is either that,
    /// or moving the resource's registration out of the gate (and onto the
    /// allowlist) the way `RenderControlsPlugin` did.
    #[test]
    fn shipping_code_does_not_require_dev_only_resources() {
        use std::path::{Path, PathBuf};

        fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
            for entry in std::fs::read_dir(dir).expect("source dir is readable") {
                let path = entry.expect("dir entry").path();
                if path.is_dir() {
                    rust_files(&path, out);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    out.push(path);
                }
            }
        }

        /// Code only: drops `//` comments and all whitespace, so `Res<'w, T>`
        /// and `Res< T >` compare equal to their compact forms.
        fn code_without_comments(line: &str) -> String {
            let code = line.split("//").next().unwrap_or("");
            code.chars().filter(|c| !c.is_whitespace()).collect()
        }

        let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
        let dev_dir = src.join("plugins").join("dev");

        // 1. resource types defined in the dev module
        let mut dev_files = Vec::new();
        rust_files(&dev_dir, &mut dev_files);
        let mut dev_only = Vec::new();
        for file in &dev_files {
            let text = std::fs::read_to_string(file).expect("dev source is readable");
            let mut lines = text.lines();
            while let Some(line) = lines.next() {
                let line = line.trim();
                let is_resource_derive = line.starts_with("#[derive(")
                    && line
                        .split(|c: char| !c.is_alphanumeric() && c != '_')
                        .any(|token| token == "Resource");
                if !is_resource_derive {
                    continue;
                }
                let name = lines
                    .by_ref()
                    .map(str::trim)
                    .find_map(|l| {
                        let rest = l
                            .strip_prefix("pub ")
                            .or_else(|| l.strip_prefix("pub(crate) "))
                            .unwrap_or(l);
                        rest.strip_prefix("struct ")
                            .or_else(|| rest.strip_prefix("enum "))
                    })
                    .and_then(|rest| {
                        rest.split(|c: char| !c.is_alphanumeric() && c != '_')
                            .next()
                    })
                    .expect("a Resource derive is followed by its type")
                    .to_string();
                if !UNGATED_DEV_RESOURCES.contains(&name.as_str()) {
                    dev_only.push(name);
                }
            }
        }
        // Precondition: the scan really finds the gated resources, or the
        // check below would pass vacuously.
        for known in ["CosSpawnerState", "GmCommandsState", "SheenDebug"] {
            assert!(
                dev_only.iter().any(|name| name == known),
                "scan missed {known}"
            );
        }

        // 2. no hard reads of them outside the dev module
        let mut shipping_files = Vec::new();
        rust_files(&src, &mut shipping_files);
        shipping_files.retain(|path| !path.starts_with(&dev_dir));
        let mut offences = Vec::new();
        for file in &shipping_files {
            let text = std::fs::read_to_string(file).expect("source is readable");
            for (number, line) in text.lines().enumerate() {
                let code = code_without_comments(line);
                for name in &dev_only {
                    let hard_reads = [
                        format!("Res<{name}>"),
                        format!("ResMut<{name}>"),
                        format!("Res<'w,{name}>"),
                        format!("ResMut<'w,{name}>"),
                        format!("resource::<{name}>"),
                        format!("resource_mut::<{name}>"),
                        format!("resource_changed::<{name}>"),
                    ];
                    let soft_reads = [
                        format!("Option<Res<{name}>>"),
                        format!("Option<ResMut<{name}>>"),
                        format!("Option<Res<'w,{name}>>"),
                        format!("Option<ResMut<'w,{name}>>"),
                    ];
                    let hard = hard_reads
                        .iter()
                        .map(|needle| code.matches(needle.as_str()).count())
                        .sum::<usize>();
                    let soft = soft_reads
                        .iter()
                        .map(|needle| code.matches(needle.as_str()).count())
                        .sum::<usize>();
                    if hard > soft {
                        offences.push(format!(
                            "{}:{}: {name}",
                            file.strip_prefix(&src).unwrap_or(file).display(),
                            number + 1
                        ));
                    }
                }
            }
        }
        assert!(
            offences.is_empty(),
            "shipping code requires resources that only exist with `dev_tools: true` \
             (the shipped config.example.yaml has it off, so the client would panic \
             on startup). Read them as Option<Res<_>> or register them outside the \
             dev_tools gate and add them to UNGATED_DEV_RESOURCES:\n{}",
            offences.join("\n")
        );
    }
}
