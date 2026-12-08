//! The quest journal window (`KeyQuest`, `Q` by default). State and the pure
//! view functions are in [`model`], the window in [`ui`].

pub mod model;
pub mod ui;

use bevy::prelude::*;

/// Self-registration for the quest window. The HUD registry holds one line per
/// window, so this file owns every system the journal needs.
pub struct QuestWindowPlugin;

impl Plugin for QuestWindowPlugin {
    fn build(&self, app: &mut App) {
        use crate::scenes::SceneState;

        app.init_resource::<model::QuestWindowState>()
            .init_resource::<model::QuestJournal>()
            .add_systems(OnEnter(SceneState::GameWorld), ui::spawn_quest_window)
            .add_systems(
                OnExit(SceneState::GameWorld),
                (ui::cleanup_quest_window, model::reset_journal),
            )
            .add_systems(
                Update,
                (
                    model::toggle_quest
                        .run_if(not(crate::plugins::settings::keymap::text_field_focused)),
                    model::seed_journal,
                    // Chained so a toggle or a click is painted the same frame.
                    (
                        ui::apply_quest_visibility,
                        ui::refresh_quest_board.run_if(ui::quest_board_needs_refresh),
                    )
                        .chain(),
                )
                    .chain()
                    .run_if(in_state(SceneState::GameWorld)),
            );
    }
}
