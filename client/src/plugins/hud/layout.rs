//! Spawn HUD controls straight from the original's resinfo layout files.
//!
//! Idea: the original never hard-codes a window. Every window is a retained
//! tree read from `Media.pk2\resinfo\*.txt` ("Interface Text"): each control
//! carries its own rect, art (`DDJ` + UV corners), colours, text key and
//! alignment, and the window's code only finds its children *by control ID*
//! to give them behaviour. Our HUD windows instead copy those rects into Rust
//! constants by hand, one citation comment each. This module is the other
//! way round: a window asks for the controls it wants, gets one Bevy UI node
//! per control placed and painted from the data, and binds behaviour through
//! the returned [`LayoutEntities`] map. The layout then matches the original
//! by construction instead of by transcription.
//!
//! What the data alone decides (spec: the ferdoran/silkroad-re UI notes,
//! measured over all 238 Interface Text files):
//!
//! - **Placement.** `Rect` is window-local and absolute for every control,
//!   nested or not, so all controls of a window are siblings under one parent.
//! - **Draw order.** The first control listed is the topmost, so controls are
//!   spawned in reverse and Bevy's later-sibling-on-top rule reproduces it.
//! - **Frames.** A `DDJ` ending in `_` is not a file but the prefix of an
//!   8-piece frame (`left_up … right_down`, no centre). Pieces are laid out
//!   from their own art sizes once loaded, with the same 1-unit join overlap
//!   as `game_window`'s chrome.
//! - **Tiles.** `CIFNormalTile` repeats its art instead of stretching it.
//! - **Atlas cut-outs.** `UV_LT`/`UV_RB` other than the full `0,0`-`1,1`
//!   select a sub-rect of the art; it is converted to pixels once the image's
//!   size is known.
//! - **Text.** `Text` is a `textuisystem` key, drawn in the control's
//!   `FontColor` with its `HAlign`/`VAlign`.
//! - **Art-sized controls.** A `Rect` with a zero width or height (`0,299,0,0`
//!   for the skill window's SP box, `56,339,0,0` for every party button) means
//!   "as big as the art": the size is taken from the image (or its UV cut)
//!   once it has loaded. Most decorations and buttons in the corpus are
//!   authored this way.
//! - **`Color` is not a tint.** It is an editor colour: sibling controls carry
//!   unrelated random values (`255,72,211,143` on the SP box, `255,23,197,62`
//!   on the number next to it, `255,207,364,303` — not even a colour — on the
//!   party sub-frame), so painting with it would dye every piece of art. Art
//!   is drawn untinted, like the original.
//!
//! What the caller still decides: which controls to spawn, the font (the
//! `FontIndex` → face mapping is [U] in this client, see `FontAssets`), and
//! all behaviour.

use std::collections::HashMap;

use bevy::prelude::*;

use crate::assets::resinfo::interface_text::{Element, InterfaceText, Properties, Section, Value};
use crate::plugins::hud::game_window::abs_node;
use crate::plugins::textdata::ClientUiStrings;

/// Registers the layout cache and the systems that finish art-size-dependent
/// controls (atlas cut-outs and frames) once their images have loaded.
pub struct HudLayoutPlugin;

impl Plugin for HudLayoutPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<HudLayouts>()
            .add_systems(Update, (resolve_layout_art, resolve_layout_frames));
    }
}

/// The resinfo files windows have asked for, by file name (`ifskill.txt`).
///
/// Loading is asynchronous like every other PK2 read, so a window requests
/// its file early and builds the data-driven part of itself on the first
/// frame [`HudLayouts::get`] answers.
#[derive(Resource, Default)]
pub struct HudLayouts {
    files: HashMap<String, Handle<InterfaceText>>,
}

impl HudLayouts {
    /// Start loading `file` from `Media.pk2\resinfo\` (idempotent).
    pub fn request(&mut self, asset_server: &AssetServer, file: &str) {
        self.files
            .entry(file.to_string())
            .or_insert_with(|| asset_server.load(format!("media://resinfo/{file}")));
    }

    /// The parsed file, once loaded.
    pub fn get<'a>(
        &self,
        file: &str,
        assets: &'a Assets<InterfaceText>,
    ) -> Option<&'a InterfaceText> {
        assets.get(self.files.get(file)?)
    }

    /// Whether `file` was requested and its load failed (missing from the
    /// user's PK2, or not Interface Text), so a waiting window can give up.
    pub fn failed(&self, file: &str, asset_server: &AssetServer) -> bool {
        self.files
            .get(file)
            .is_some_and(|handle| asset_server.load_state(handle).is_failed())
    }
}

/// The section that declares the control named `control`.
///
/// Windows are looked up by a control they are known to contain rather than
/// by section name: most files name their main section `Create`, so the name
/// alone does not say which window it is.
pub fn section_with<'a>(text: &'a InterfaceText, control: &str) -> Option<&'a Section> {
    text.0
        .iter()
        .find(|section| section.structs.iter().any(|e| e.name == control))
}

/// A section's control by name.
pub fn control<'a>(section: &'a Section, name: &str) -> Option<&'a Element> {
    section.structs.iter().find(|e| e.name == name)
}

/// A section's control by its `ID` — how the original's window code finds
/// its children.
pub fn control_by_id(section: &Section, id: i32) -> Option<&Element> {
    section
        .structs
        .iter()
        .find(|e| matches!(e.entries.get("ID"), Some(Value::Integer(v)) if *v == id))
}

/// The spawned controls, for binding behaviour.
#[derive(Debug, Default)]
pub struct LayoutEntities {
    pub by_name: HashMap<String, Entity>,
    pub by_id: HashMap<i32, Entity>,
    /// The `Text` child of each control that has one, by control `ID` — what
    /// a window writes its live values into.
    pub text_by_id: HashMap<i32, Entity>,
}

/// What a control paints, decided from its `DDJ` and class alone.
#[derive(Debug, Clone, PartialEq)]
pub enum Art {
    None,
    /// One image, stretched to the rect (or tiled, for `CIFNormalTile`).
    Image {
        path: String,
        tiled: bool,
    },
    /// An 8-piece frame: `{prefix}left_up.ddj` … `{prefix}right_down.ddj`.
    Frame {
        prefix: String,
    },
}

/// The 8 frame pieces, in the order [`frame_piece_rects`] returns them.
pub const FRAME_PIECES: [&str; 8] = [
    "left_up",
    "mid_up",
    "right_up",
    "left_side",
    "right_side",
    "left_down",
    "mid_down",
    "right_down",
];

/// A resinfo `DDJ` value as an asset path: the data spells paths with
/// (doubled) backslashes and relative to the Media root.
pub fn media_path(ddj: &str) -> String {
    format!("media://{}", ddj.replace("\\\\", "/").replace('\\', "/"))
}

/// Classify a control's art.
pub fn art_of(element: &Element) -> Art {
    let ddj = match element.entries.get("DDJ") {
        Some(Value::Str(s)) if !s.is_empty() => s.as_str(),
        _ => return Art::None,
    };
    if ddj.ends_with('_') {
        Art::Frame {
            prefix: media_path(ddj),
        }
    } else {
        Art::Image {
            path: media_path(ddj),
            tiled: element.typ == "CIFNormalTile",
        }
    }
}

/// The UV corners as a sub-rect selector, or `None` for the whole image.
/// Only `UV_LT` and `UV_RB` are used: every corpus quad is axis-aligned.
pub fn uv_cut(props: &Properties) -> Option<(Vec2, Vec2)> {
    let (lt, rb) = (props.uv_lt, props.uv_rb);
    let whole = lt == Vec2::ZERO && rb == Vec2::ONE;
    // an all-zero quad is a control that never set its UVs: whole image too
    let unset = lt == Vec2::ZERO && rb == Vec2::ZERO;
    (!whole && !unset).then_some((lt, rb))
}

/// The pixel rect of a UV cut against an image of `size` pixels.
pub fn uv_pixel_rect(lt: Vec2, rb: Vec2, size: Vec2) -> Rect {
    Rect::from_corners(lt * size, rb * size)
}

/// Window-unit rects `(x, y, w, h)` of the 8 frame pieces inside a `w`×`h`
/// box, from the pieces' own art sizes (in [`FRAME_PIECES`] order).
///
/// Corners keep their art size; mids and sides span the gap between them and
/// overlap their neighbours by 1 unit, as `game_window`'s chrome does:
/// butt-joined rects can land on fractional pixels when scaled and open a
/// 1px seam, and the frame art is opaque and continuous at the joins.
pub fn frame_piece_rects(w: f32, h: f32, sizes: [Vec2; 8]) -> [(f32, f32, f32, f32); 8] {
    let [lu, mu, ru, ls, rs, ld, md, rd] = sizes;
    [
        (0.0, 0.0, lu.x, lu.y),
        (lu.x - 1.0, 0.0, w - lu.x - ru.x + 2.0, mu.y),
        (w - ru.x, 0.0, ru.x, ru.y),
        (0.0, lu.y - 1.0, ls.x, h - lu.y - ld.y + 2.0),
        (w - rs.x, ru.y - 1.0, rs.x, h - ru.y - rd.y + 2.0),
        (0.0, h - ld.y, ld.x, ld.y),
        (ld.x - 1.0, h - md.y, w - ld.x - rd.x + 2.0, md.y),
        (w - rd.x, h - rd.y, rd.x, rd.y),
    ]
}

/// A control's `Rect` as `(x, y, w, h)` window units — for a window that
/// only needs the data's placement of an area it fills itself (a scroll
/// region, a slot row).
pub fn control_rect(element: &Element) -> (f32, f32, f32, f32) {
    rect_of(&Properties::from(&element.entries))
}

fn rect_of(props: &Properties) -> (f32, f32, f32, f32) {
    let r = props.rect;
    (r.min.x, r.min.y, r.width(), r.height())
}

/// Spawn `controls` (in file order) as children of `parent` at HUD scale `s`.
///
/// `font` styles every text control; its size is in window units and is
/// scaled with the rest.
pub fn spawn_controls<'a>(
    commands: &mut Commands,
    asset_server: &AssetServer,
    strings: &ClientUiStrings,
    font: &TextFont,
    controls: impl DoubleEndedIterator<Item = &'a Element>,
    parent: Entity,
    s: f32,
) -> LayoutEntities {
    let mut out = LayoutEntities::default();
    // first listed = topmost, and Bevy draws later siblings on top
    for element in controls.rev() {
        let (entity, text) =
            spawn_control(commands, asset_server, strings, font, element, parent, s);
        out.by_name.insert(element.name.clone(), entity);
        if let Some(Value::Integer(id)) = element.entries.get("ID") {
            out.by_id.insert(*id, entity);
            if let Some(text) = text {
                out.text_by_id.insert(*id, text);
            }
        }
    }
    out
}

fn spawn_control(
    commands: &mut Commands,
    asset_server: &AssetServer,
    strings: &ClientUiStrings,
    font: &TextFont,
    element: &Element,
    parent: Entity,
    s: f32,
) -> (Entity, Option<Entity>) {
    let props = Properties::from(&element.entries);
    let rect = rect_of(&props);
    let art_sized = rect.2 == 0.0 || rect.3 == 0.0;
    let mut entity = commands.spawn((
        Name::new(element.name.clone()),
        abs_node(rect, s),
        Pickable::IGNORE,
        ChildOf(parent),
    ));

    let art = art_of(element);
    // An art-less control is a label: it gets its text node even when the
    // data leaves `Text` empty, because that is the control a window fills
    // with a live value (a counter, a name).
    let is_label = art == Art::None;
    let is_frame = matches!(art, Art::Frame { .. });
    match art {
        Art::None => {}
        Art::Image { path, tiled } => {
            let image_mode = if tiled {
                NodeImageMode::Tiled {
                    tile_x: true,
                    tile_y: true,
                    stretch_value: s,
                }
            } else {
                NodeImageMode::Stretch
            };
            let image = asset_server.load(path);
            entity.insert(ImageNode {
                image: image.clone(),
                image_mode,
                ..default()
            });
            let cut = uv_cut(&props);
            if cut.is_some() || art_sized {
                entity.insert(LayoutArt {
                    image,
                    cut,
                    art_sized,
                    scale: s,
                });
            }
        }
        Art::Frame { prefix } => {
            entity.insert(LayoutFrame {
                pieces: FRAME_PIECES.map(|p| asset_server.load(format!("{prefix}{p}.ddj"))),
                size: Vec2::new(rect.2, rect.3),
                scale: s,
            });
        }
    }

    // A frame's `Text` (the party sub-frame's `UIIT_STT_PARTY_INFO`) is a
    // caption its window code places, not a label over the ring.
    let mut text_entity = None;
    if is_label || (!props.text.is_empty() && !is_frame) {
        let text = strings.get(&props.text).unwrap_or(&props.text).to_string();
        let mut font = font.clone();
        font.font_size = scaled_font_size(&font.font_size, s);
        let id = entity.id();
        text_entity = Some(
            entity
                .commands()
                .spawn((
                    Text::new(text),
                    font,
                    TextColor(props.font_color),
                    Pickable::IGNORE,
                    ChildOf(id),
                ))
                .id(),
        );
        let mut node = abs_node(rect, s);
        node.justify_content = props.horizontal_align;
        node.align_items = align_items(props.vertical_align);
        entity.insert(node);
    }
    (entity.id(), text_entity)
}

fn scaled_font_size(size: &bevy::text::FontSize, s: f32) -> bevy::text::FontSize {
    match size {
        bevy::text::FontSize::Px(px) => bevy::text::FontSize::Px(px * s),
        other => other.clone(),
    }
}

/// `Properties` keeps the vertical arm as an `AlignSelf`; a container lays
/// its text out with the matching `AlignItems`.
fn align_items(v: bevy::ui::AlignSelf) -> AlignItems {
    match v {
        bevy::ui::AlignSelf::Center => AlignItems::Center,
        bevy::ui::AlignSelf::FlexEnd => AlignItems::FlexEnd,
        _ => AlignItems::FlexStart,
    }
}

/// An image control waiting for its art's pixel size: to cut its UV
/// sub-rect out of it, to take its own size from it (a zero `Rect` extent),
/// or both.
#[derive(Component)]
pub struct LayoutArt {
    image: Handle<Image>,
    cut: Option<(Vec2, Vec2)>,
    art_sized: bool,
    scale: f32,
}

/// A frame control waiting for its 8 pieces' art sizes.
#[derive(Component)]
pub struct LayoutFrame {
    pieces: [Handle<Image>; 8],
    size: Vec2,
    scale: f32,
}

fn resolve_layout_art(
    mut commands: Commands,
    images: Res<Assets<Image>>,
    mut pending: Query<(Entity, &LayoutArt, &mut ImageNode, &mut Node)>,
) {
    for (entity, art, mut image_node, mut node) in &mut pending {
        let Some(image) = images.get(&art.image) else {
            continue;
        };
        let size = image.size_f32();
        let drawn = match art.cut {
            Some((lt, rb)) => {
                let cut = uv_pixel_rect(lt, rb, size);
                image_node.rect = Some(cut);
                cut.size()
            }
            None => size,
        };
        if art.art_sized {
            node.width = Val::Px(drawn.x * art.scale);
            node.height = Val::Px(drawn.y * art.scale);
        }
        commands.entity(entity).remove::<LayoutArt>();
    }
}

fn resolve_layout_frames(
    mut commands: Commands,
    images: Res<Assets<Image>>,
    pending: Query<(Entity, &LayoutFrame)>,
) {
    for (entity, frame) in &pending {
        let mut sizes = [Vec2::ZERO; 8];
        for (size, piece) in sizes.iter_mut().zip(&frame.pieces) {
            match images.get(piece) {
                Some(image) => *size = image.size_f32(),
                None => break,
            }
        }
        if sizes.contains(&Vec2::ZERO) {
            continue;
        }
        let rects = frame_piece_rects(frame.size.x, frame.size.y, sizes);
        commands
            .entity(entity)
            .remove::<LayoutFrame>()
            .with_children(|parent| {
                for (rect, image) in rects.into_iter().zip(frame.pieces.clone()) {
                    parent.spawn((
                        abs_node(rect, frame.scale),
                        ImageNode {
                            image,
                            image_mode: NodeImageMode::Stretch,
                            ..default()
                        },
                        // under any child the window adds to the frame
                        ZIndex(-1),
                        Pickable::IGNORE,
                    ));
                }
            });
    }
}

#[cfg(test)]
mod test {
    use super::*;

    /// One section the way the corpus writes it: the bottom box of a window,
    /// two labels over it (listed first, so drawn on top), and a frame.
    fn fixture() -> InterfaceText {
        let body = r#"
            Section = Create,"0","0"
            {
                GDR_LABEL:CIFStatic
                {
                    ClientRect=RECT,"0,0,0,0"
                    Color=COLOR,"255,255,255,255"
                    DDJ=STRING,""
                    FontColor=COLOR,"255,255,217,83"
                    FontIndex=INTEGER,"0"
                    HAlign=INTEGER,"0"
                    ID=INTEGER,"21"
                    Rect=RECT,"14,311,70,12"
                    Style=INTEGER,"0"
                    SubSection=STRING,""
                    Text=STRING,"UIIT_STT_SKILLPOINT"
                    UV_LB=POINT,"0,1"
                    UV_LT=POINT,"0,0"
                    UV_RB=POINT,"1,1"
                    UV_RT=POINT,"1,0"
                    VAlign=INTEGER,"1"
                }
                GDR_BOX:CIFStatic
                {
                    ClientRect=RECT,"0,0,0,0"
                    Color=COLOR,"255,72,211,143"
                    DDJ=STRING,"interface\\skill\\skl_wnd_box.ddj"
                    FontColor=COLOR,"255,255,255,255"
                    FontIndex=INTEGER,"0"
                    HAlign=INTEGER,"0"
                    ID=INTEGER,"20"
                    Rect=RECT,"0,299,364,36"
                    Style=INTEGER,"0"
                    SubSection=STRING,""
                    Text=STRING,""
                    UV_LB=POINT,"0,0.5"
                    UV_LT=POINT,"0,0"
                    UV_RB=POINT,"0.5,0.5"
                    UV_RT=POINT,"0.5,0"
                    VAlign=INTEGER,"0"
                }
                GDR_FRAME:CIFFrame
                {
                    ClientRect=RECT,"0,0,0,0"
                    Color=COLOR,"255,255,255,255"
                    DDJ=STRING,"interface\\inventory\\int_window_"
                    FontColor=COLOR,"255,255,255,255"
                    FontIndex=INTEGER,"0"
                    HAlign=INTEGER,"0"
                    ID=INTEGER,"3"
                    Rect=RECT,"6,29,351,270"
                    Style=INTEGER,"0"
                    SubSection=STRING,""
                    Text=STRING,""
                    UV_LB=POINT,"0,1"
                    UV_LT=POINT,"0,0"
                    UV_RB=POINT,"1,1"
                    UV_RT=POINT,"1,0"
                    VAlign=INTEGER,"0"
                }
                GDR_TILE:CIFNormalTile
                {
                    ClientRect=RECT,"0,0,0,0"
                    Color=COLOR,"255,255,255,255"
                    DDJ=STRING,"interface\\ifcommon\\bg_tile.ddj"
                    FontColor=COLOR,"255,255,255,255"
                    FontIndex=INTEGER,"0"
                    HAlign=INTEGER,"0"
                    ID=INTEGER,"4"
                    Rect=RECT,"0,0,10,10"
                    Style=INTEGER,"0"
                    SubSection=STRING,""
                    Text=STRING,""
                    UV_LB=POINT,"0,0"
                    UV_LT=POINT,"0,0"
                    UV_RB=POINT,"0,0"
                    UV_RT=POINT,"0,0"
                    VAlign=INTEGER,"0"
                }
            }
        "#;
        InterfaceText::from(
            body.lines()
                .map(|l| l.trim().to_string())
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn a_window_is_found_by_a_control_it_contains() {
        let text = fixture();
        let section = section_with(&text, "GDR_BOX").expect("declared");
        assert_eq!(section.name, "Create");
        assert!(section_with(&text, "GDR_NOT_THERE").is_none());
        assert_eq!(
            control_by_id(section, 21).map(|e| e.name.as_str()),
            Some("GDR_LABEL")
        );
        assert_eq!(
            control(section, "GDR_FRAME").map(|e| e.typ.as_str()),
            Some("CIFFrame")
        );
    }

    #[test]
    fn ddj_paths_become_media_asset_paths() {
        assert_eq!(
            media_path(r"interface\\skill\\skl_wnd_box.ddj"),
            "media://interface/skill/skl_wnd_box.ddj"
        );
        assert_eq!(
            media_path(r"interface\ifcommon\x.ddj"),
            "media://interface/ifcommon/x.ddj"
        );
    }

    #[test]
    fn art_is_classified_from_the_ddj_and_the_class() {
        let text = fixture();
        let section = &text.0[0];
        assert_eq!(art_of(control(section, "GDR_LABEL").unwrap()), Art::None);
        assert_eq!(
            art_of(control(section, "GDR_BOX").unwrap()),
            Art::Image {
                path: "media://interface/skill/skl_wnd_box.ddj".into(),
                tiled: false
            }
        );
        assert_eq!(
            art_of(control(section, "GDR_FRAME").unwrap()),
            Art::Frame {
                prefix: "media://interface/inventory/int_window_".into()
            }
        );
        assert!(matches!(
            art_of(control(section, "GDR_TILE").unwrap()),
            Art::Image { tiled: true, .. }
        ));
    }

    #[test]
    fn only_a_real_cut_selects_a_sub_rect() {
        let text = fixture();
        let section = &text.0[0];
        let props = |name| Properties::from(&control(section, name).unwrap().entries);
        // full 0,0-1,1 quad and the never-set all-zero quad: the whole image
        assert_eq!(uv_cut(&props("GDR_LABEL")), None);
        assert_eq!(uv_cut(&props("GDR_TILE")), None);
        let (lt, rb) = uv_cut(&props("GDR_BOX")).expect("a quarter of the atlas");
        assert_eq!(
            uv_pixel_rect(lt, rb, Vec2::new(1024.0, 512.0)),
            Rect::new(0.0, 0.0, 512.0, 256.0)
        );
    }

    /// With 16px pieces this is exactly the ring the skill board drew by hand
    /// before (`skill_window/ui.rs`, `BOARD_FRAME_PIECE`), so moving a frame
    /// onto the layout changes no pixel.
    #[test]
    fn frame_pieces_match_the_hand_built_ring() {
        let (fw, fh, fp) = (351.0, 270.0, 16.0);
        let rects = frame_piece_rects(fw, fh, [Vec2::splat(fp); 8]);
        assert_eq!(
            rects,
            [
                (0.0, 0.0, fp, fp),
                (fp - 1.0, 0.0, fw - 2.0 * fp + 2.0, fp),
                (fw - fp, 0.0, fp, fp),
                (0.0, fp - 1.0, fp, fh - 2.0 * fp + 2.0),
                (fw - fp, fp - 1.0, fp, fh - 2.0 * fp + 2.0),
                (0.0, fh - fp, fp, fp),
                (fp - 1.0, fh - fp, fw - 2.0 * fp + 2.0, fp),
                (fw - fp, fh - fp, fp, fp),
            ]
        );
    }

    /// A zero `Rect` extent takes the art's size (here: its UV cut's) once
    /// the image is in.
    #[test]
    fn zero_extent_controls_take_the_art_size() {
        let mut app = App::new();
        app.add_plugins((
            bevy::app::TaskPoolPlugin::default(),
            bevy::asset::AssetPlugin::default(),
        ))
        .init_asset::<Image>()
        .add_systems(Update, resolve_layout_art);
        let image = app
            .world_mut()
            .resource_mut::<Assets<Image>>()
            .add(Image::new_fill(
                bevy::render::render_resource::Extent3d {
                    width: 64,
                    height: 32,
                    depth_or_array_layers: 1,
                },
                bevy::render::render_resource::TextureDimension::D2,
                &[0, 0, 0, 255],
                bevy::render::render_resource::TextureFormat::Rgba8UnormSrgb,
                bevy::asset::RenderAssetUsages::default(),
            ));
        let control = app
            .world_mut()
            .spawn((
                abs_node((10.0, 20.0, 0.0, 0.0), 2.0),
                ImageNode::new(image.clone()),
                LayoutArt {
                    image,
                    cut: Some((Vec2::ZERO, Vec2::splat(0.5))),
                    art_sized: true,
                    scale: 2.0,
                },
            ))
            .id();
        app.update();
        let node = app.world().get::<Node>(control).unwrap();
        assert_eq!((node.width, node.height), (Val::Px(64.0), Val::Px(32.0)));
        assert_eq!(
            app.world().get::<ImageNode>(control).unwrap().rect,
            Some(Rect::new(0.0, 0.0, 32.0, 16.0))
        );
        assert!(app.world().get::<LayoutArt>(control).is_none());
    }

    /// Spawning places every control from its own rect, keys it by name and
    /// ID, resolves its text key, and keeps the file's draw order.
    #[test]
    fn controls_spawn_from_their_data() {
        let mut app = App::new();
        app.add_plugins((
            bevy::app::TaskPoolPlugin::default(),
            bevy::asset::AssetPlugin::default(),
        ))
        .init_asset::<Image>();
        let text = fixture();
        let strings =
            ClientUiStrings::from_tsv("1\tUIIT_STT_SKILLPOINT\t\t\t\t\t\t\t\tSkill point\n");
        let parent = app.world_mut().spawn(Node::default()).id();

        let world = app.world_mut();
        let server = world.resource::<AssetServer>().clone();
        let mut queue = bevy::ecs::world::CommandQueue::default();
        let spawned = {
            let mut commands = Commands::new(&mut queue, world);
            let section = &text.0[0];
            spawn_controls(
                &mut commands,
                &server,
                &strings,
                &TextFont::default(),
                [
                    control(section, "GDR_LABEL").unwrap(),
                    control(section, "GDR_BOX").unwrap(),
                ]
                .into_iter(),
                parent,
                2.0,
            )
        };
        queue.apply(world);

        let label = spawned.by_id[&21];
        let boxed = spawned.by_name["GDR_BOX"];
        let node = world.get::<Node>(boxed).unwrap();
        assert_eq!((node.left, node.top), (Val::Px(0.0), Val::Px(598.0)));
        assert_eq!((node.width, node.height), (Val::Px(728.0), Val::Px(72.0)));
        assert!(
            world.get::<LayoutArt>(boxed).is_some(),
            "the cut waits for the art"
        );
        assert_eq!(
            world.get::<ImageNode>(boxed).unwrap().color,
            Color::WHITE,
            "the editor Color is not a tint"
        );

        let label_node = world.get::<Node>(label).unwrap();
        assert_eq!(label_node.align_items, AlignItems::Center);
        let child = world.get::<Children>(label).unwrap()[0];
        assert_eq!(world.get::<Text>(child).unwrap().0, "Skill point");
        assert_eq!(
            spawned.text_by_id[&21], child,
            "the label's text is bindable by ID"
        );
        assert!(
            !spawned.text_by_id.contains_key(&20),
            "art without text gets no text node"
        );
        assert_eq!(
            world.get::<TextColor>(child).unwrap().0,
            Color::srgba_u8(255, 217, 83, 255)
        );

        // GDR_LABEL is listed first, so it is spawned last and draws on top
        let order = &world.get::<Children>(parent).unwrap()[..];
        assert_eq!(order, &[boxed, label]);
    }
}
