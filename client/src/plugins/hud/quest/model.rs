//! Quest journal state and the pure functions the window's view needs.
//!
//! Idea: the journal is **wire-first, table-decorated**. The server owns which
//! quests a character has; `questdata.txt` / `questcontentsdata.txt` only say
//! what a quest id is called, what level it wants and what its objectives
//! read (`assets/textdata/quest.rs` explains why the two tables are joined by
//! two independent keys). So [`QuestJournal`] holds ids the wire sent and
//! nothing else, and [`quest_detail`] turns one id into display text against
//! the tables, falling back to the raw codename or id instead of inventing a
//! title.
//!
//! What the wire gives us today, and what it does not:
//!
//! * **Completed quests: verified.** CHARACTER_DATA (0x3013) carries the
//!   completed-id list, and `packets::agent::character_data::QuestSection`
//!   decodes it. The journal is seeded from it when the player spawns.
//! * **In-progress quests: unknown.** The active-quest records that follow
//!   that list have no published layout and no capture on this machine, so
//!   the parser stops at a non-zero count rather than guess. Likewise for the
//!   quest update opcodes. [`QuestJournal::active`] is therefore `None`
//!   ("not known"), which the window shows as such — an empty list would
//!   claim the character has no quests.
//!
//! The day a capture pins those layouts, the parser writes
//! `Some(Vec<ActiveQuest>)` here and the window needs no change.

use bevy::prelude::*;

use crate::assets::textdata::quest::{conventional_title_key, QuestTable};
use crate::assets::textdata::questreward::QuestRewardValue;
use crate::plugins::hud::chat::model::ChatState;
use crate::plugins::net::character_info::CharacterInfo;
use crate::plugins::player::Player;
use crate::plugins::settings::keymap::KEY_QUEST;
use crate::plugins::settings::options::GameOptions;

/// Which list the window shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum QuestTab {
    #[default]
    InProgress,
    Completed,
}

/// Whether the quest window is up, which tab it shows and which quest the
/// detail pane describes. Toggled by `KeyQuest` (`Q` by default).
#[derive(Resource, Default, Debug)]
pub struct QuestWindowState {
    pub open: bool,
    pub tab: QuestTab,
    pub selected: Option<u32>,
}

/// One in-progress quest as the wire will describe it: the quest id and the
/// `SN_CON_*` objective keys the server sends per objective. Nothing writes
/// one yet (see the module note).
#[derive(Clone, Debug, PartialEq)]
pub struct ActiveQuest {
    pub id: u32,
    pub objective_keys: Vec<String>,
}

/// The character's quests, as the server reported them.
#[derive(Resource, Default, Debug)]
pub struct QuestJournal {
    /// Completed quest ids, in wire order.
    pub completed: Vec<u32>,
    /// In-progress quests; `None` while their wire layout is unknown.
    pub active: Option<Vec<ActiveQuest>>,
}

impl QuestJournal {
    /// The ids the given tab lists.
    pub fn ids(&self, tab: QuestTab) -> Vec<u32> {
        match tab {
            QuestTab::Completed => self.completed.clone(),
            QuestTab::InProgress => self
                .active
                .as_deref()
                .unwrap_or_default()
                .iter()
                .map(|quest| quest.id)
                .collect(),
        }
    }

    /// The wire's objective keys for an in-progress quest, if it is one.
    pub fn active_objectives(&self, id: u32) -> Option<&[String]> {
        self.active
            .as_deref()?
            .iter()
            .find(|quest| quest.id == id)
            .map(|quest| quest.objective_keys.as_slice())
    }
}

/// The `KeyQuest` shortcut toggles the window, unless the chat input is
/// capturing keystrokes. Rebindable via the Key Map tab.
pub fn toggle_quest(
    keys: Res<ButtonInput<KeyCode>>,
    chat: Res<ChatState>,
    options: Res<GameOptions>,
    mut state: ResMut<QuestWindowState>,
) {
    let Some(key) = options.key_for(KEY_QUEST) else {
        return;
    };
    if keys.just_pressed(key) && !chat.input_open {
        state.open = !state.open;
    }
}

/// Seed the journal from the CHARACTER_DATA record when the player spawns.
pub fn seed_journal(
    added: Query<&CharacterInfo, (With<Player>, Added<CharacterInfo>)>,
    mut journal: ResMut<QuestJournal>,
    mut state: ResMut<QuestWindowState>,
) {
    let Some(info) = added.iter().next() else {
        return;
    };
    journal.completed = info.completed_quests.clone();
    journal.active = None;
    state.selected = None;
}

/// Forget the character's quests when leaving the world.
pub fn reset_journal(mut journal: ResMut<QuestJournal>, mut state: ResMut<QuestWindowState>) {
    *journal = QuestJournal::default();
    *state = QuestWindowState::default();
}

/// Everything the detail pane draws for one quest.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct QuestDetail {
    pub title: String,
    /// `questdata.txt` column 3; `None` when the table has no row for the id.
    pub required_level: Option<u8>,
    pub objectives: Vec<String>,
    /// Title of the quest this one chains into.
    pub follow_up: Option<String>,
    pub reward: Option<QuestRewardValue>,
}

/// The display title for a quest id: the table's title key (or the
/// `SN_<codename>` convention for a titleless row) through the speech table,
/// then the codename, then the bare id. Never an invented name.
pub fn quest_title<'a>(
    table: Option<&QuestTable>,
    speech: impl Fn(&str) -> Option<&'a str>,
    id: u32,
) -> String {
    let Some(row) = table.and_then(|table| table.quest(id)) else {
        return format!("#{id}");
    };
    let key = row
        .title_key
        .clone()
        .unwrap_or_else(|| conventional_title_key(&row.codename));
    speech(&key).unwrap_or(&row.codename).to_string()
}

/// Build the detail pane for `id`.
///
/// Objectives prefer the wire's keys (`wire_objectives`, for an in-progress
/// quest) over the table's, since the server is what the player is actually
/// doing; a completed quest has only the table's. A key the speech table does
/// not carry is shown raw rather than dropped, so a missing string is visible.
pub fn quest_detail<'a>(
    table: Option<&QuestTable>,
    speech: impl Fn(&str) -> Option<&'a str> + Copy,
    reward: impl Fn(u32) -> Option<QuestRewardValue>,
    wire_objectives: Option<&[String]>,
    id: u32,
) -> QuestDetail {
    let row = table.and_then(|table| table.quest(id));
    let contents = row.and_then(|row| table.and_then(|table| table.contents(&row.codename)));
    let objective_keys: &[String] = match (wire_objectives, contents) {
        (Some(keys), _) => keys,
        (None, Some(contents)) => &contents.objective_keys,
        (None, None) => &[],
    };
    let follow_up = contents.and_then(|contents| contents.follow_up.as_deref());
    QuestDetail {
        title: quest_title(table, speech, id),
        required_level: row.map(|row| row.required_level),
        objectives: objective_keys
            .iter()
            .map(|key| speech(key).unwrap_or(key).to_string())
            .collect(),
        follow_up: follow_up.map(|codename| {
            speech(&conventional_title_key(codename))
                .unwrap_or(codename)
                .to_string()
        }),
        reward: reward(id),
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use std::collections::HashMap;

    /// Rows in the file's own shape (the same ones `textdata::quest` tests).
    const QUESTDATA: &str =
        "1\t3\tQNO_CH_SMITH_1\t0\t<KOR>\tSN_QNO_CH_SMITH_1\tx\txxx\tx\tx\tx\t\n\
         1\t57\tQNO_CH_GENARAL_1\t13\t<KOR>\tSN_QNO_CH_GENARAL_1\tx\txxx\tx\tx\tx\t\n\
         1\t1\tQEVENT_GUIDE\t0\t<KOR>\txxx\txxx\txxx\txxx\txxx\txxx\t";
    const QUESTCONTENTS: &str = "QNO_CH_GENARAL_1\t<KOR>\t0\tQNO_CH_GENARAL_2\t1\tSN_CON_QNO_CH_GENARAL_1_01\tSN_CON_QNO_CH_GENARAL_1_02\txxx\txxx\txxx\txxx\txxx\txxx\t0\txxx\txxx\t0\n\
         QNO_CH_SMITH_1\t<KOR>\t0\txxx\t1\tSN_CON_QNO_CH_SMITH_1\txxx\txxx\txxx\txxx\txxx\txxx\txxx\t0\txxx\txxx\t0";

    fn table() -> QuestTable {
        QuestTable::parse(QUESTDATA, QUESTCONTENTS)
    }

    fn speech() -> HashMap<&'static str, &'static str> {
        HashMap::from([
            ("SN_QNO_CH_GENARAL_1", "General's Request"),
            ("SN_QNO_CH_GENARAL_2", "General's Second Request"),
            ("SN_CON_QNO_CH_GENARAL_1_01", "Hunt 10 wolves"),
        ])
    }

    #[test]
    fn a_title_comes_from_the_speech_table_then_the_codename_then_the_id() {
        let table = table();
        let speech = speech();
        let lookup = |key: &str| speech.get(key).copied();
        assert_eq!(quest_title(Some(&table), lookup, 57), "General's Request");
        // a row whose string is missing shows its codename
        assert_eq!(quest_title(Some(&table), lookup, 3), "QNO_CH_SMITH_1");
        // the titleless row falls back through the SN_<codename> convention
        assert_eq!(quest_title(Some(&table), lookup, 1), "QEVENT_GUIDE");
        // an id the table does not carry, or no table at all
        assert_eq!(quest_title(Some(&table), lookup, 220), "#220");
        assert_eq!(quest_title(None, lookup, 57), "#57");
    }

    #[test]
    fn the_detail_joins_level_objectives_follow_up_and_reward() {
        let table = table();
        let speech = speech();
        let detail = quest_detail(
            Some(&table),
            |key: &str| speech.get(key).copied(),
            |id| (id == 57).then_some(QuestRewardValue { gold: 50, exp: 300 }),
            None,
            57,
        );
        assert_eq!(detail.title, "General's Request");
        assert_eq!(detail.required_level, Some(13));
        // a missing objective string stays visible as its key
        assert_eq!(
            detail.objectives,
            ["Hunt 10 wolves", "SN_CON_QNO_CH_GENARAL_1_02"]
        );
        assert_eq!(
            detail.follow_up.as_deref(),
            Some("General's Second Request")
        );
        assert_eq!(detail.reward, Some(QuestRewardValue { gold: 50, exp: 300 }));
    }

    #[test]
    fn wire_objectives_win_over_the_tables() {
        let table = table();
        let wire = vec!["SN_CON_QNO_CH_GENARAL_1_01".to_string()];
        let detail = quest_detail(Some(&table), |_: &str| None, |_| None, Some(&wire), 57);
        assert_eq!(detail.objectives, ["SN_CON_QNO_CH_GENARAL_1_01"]);
    }

    #[test]
    fn an_unknown_active_set_lists_nothing_but_is_not_empty_knowledge() {
        let journal = QuestJournal {
            completed: vec![3, 57],
            active: None,
        };
        assert_eq!(journal.ids(QuestTab::Completed), [3, 57]);
        assert!(journal.ids(QuestTab::InProgress).is_empty());
        assert!(journal.active.is_none(), "unknown, not 'no quests'");

        let journal = QuestJournal {
            completed: vec![],
            active: Some(vec![ActiveQuest {
                id: 57,
                objective_keys: vec!["SN_CON_QNO_CH_GENARAL_1_01".into()],
            }]),
        };
        assert_eq!(journal.ids(QuestTab::InProgress), [57]);
        assert_eq!(journal.active_objectives(57).map(<[String]>::len), Some(1));
        assert_eq!(journal.active_objectives(3), None);
    }

    /// End to end through the real systems: the player's CHARACTER_DATA seeds
    /// the completed list.
    #[test]
    fn spawning_the_player_seeds_the_completed_list() {
        let mut app = App::new();
        app.init_resource::<QuestJournal>()
            .init_resource::<QuestWindowState>()
            .add_systems(Update, seed_journal);
        app.world_mut().spawn((
            Player,
            CharacterInfo {
                completed_quests: vec![3, 6, 57],
                ..default()
            },
        ));
        app.update();
        assert_eq!(app.world().resource::<QuestJournal>().completed, [3, 6, 57]);
        assert!(app.world().resource::<QuestJournal>().active.is_none());
    }
}
