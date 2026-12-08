//! The local player cannot walk out of a skill's action.
//!
//! Idea: the original client refuses locomotion while a skill's action runs
//! (its wind-up plus `Action_ActionDuration`) and only *stores* a ground click
//! made meanwhile, sending the walk once the action ends. Without that, a
//! click mid-cast moved the root at once while the body kept playing the skill
//! clip (the one-shot owns the wrapper until it finishes), so the character
//! slid across the ground in its attack pose, and the move also cancelled the
//! cast on the server.
//!
//! The emitter (`nav::decal::place_decal_on_click`) asks [`hold_if_casting`]
//! before writing a [`PlayerMoveOrder`]: mid-cast, the destination is parked
//! here instead. [`release_held_move_order`] writes the parked order as soon as
//! the body is free, so every downstream reader (local movement, the network
//! request, the attack cancel) sees one ordinary order at the right moment.
//!
//! "Mid-cast" is [`is_mid_cast`]'s answer — the body's own animation state, the
//! same test the action slot uses — rather than a duration budget, so a chain's
//! single long clip holds the lock for its whole length and a retracted
//! prediction releases it at once.

use bevy::ecs::message::{MessageCursor, Messages};
use bevy::prelude::*;

use super::{is_mid_cast, CastingWrappers, Player, PlayerMoveOrder};
use crate::plugins::combat::AttackOrder;
use crate::plugins::skills::cast::CastRequest;

/// Safety valve: a held click is released after this long even if the body
/// still reports a cast. Matches the swing queue's anti-stall bound — the
/// longest authored chain clip is 5.1 s, so past 6 s the wrapper is stuck,
/// and walking late beats never walking.
const MAX_HOLD_SECS: f64 = 6.0;

/// A ground click made while the player was mid-cast, waiting for the body.
#[derive(Resource, Default)]
pub struct HeldMoveOrder(Option<Held>);

struct Held {
    destination: Vec3,
    held_at: f64,
}

impl HeldMoveOrder {
    /// Park `destination`; a newer click replaces the parked one.
    pub fn hold(&mut self, destination: Vec3, now: f64) {
        self.0 = Some(Held {
            destination,
            held_at: now,
        });
    }

    /// Whether a click is parked.
    pub fn is_holding(&self) -> bool {
        self.0.is_some()
    }

    /// Drop the parked click (a newer command replaced it).
    pub fn clear(&mut self) {
        self.0 = None;
    }

    /// The parked click once it is due: the body is free, or it has waited
    /// out [`MAX_HOLD_SECS`].
    fn take_due(&mut self, body_free: bool, now: f64) -> Option<Vec3> {
        let due = self
            .0
            .as_ref()
            .is_some_and(|held| body_free || now - held.held_at >= MAX_HOLD_SECS);
        if due {
            self.0.take().map(|held| held.destination)
        } else {
            None
        }
    }
}

/// Whether the local player's body is mid-cast right now.
pub(crate) fn player_mid_cast(
    players: &Query<Entity, With<Player>>,
    children: &Query<&Children>,
    casting: &CastingWrappers,
) -> bool {
    players
        .single()
        .is_ok_and(|player| is_mid_cast(player, children, casting))
}

/// Write the parked click once the cast has ended. A skill press or attack
/// order made after the click is the newer command and drops it, so the walk
/// cannot fire later and cancel what the player asked for since.
#[allow(clippy::too_many_arguments)]
pub fn release_held_move_order(
    time: Res<Time>,
    mut held: ResMut<HeldMoveOrder>,
    players: Query<Entity, With<Player>>,
    children: Query<&Children>,
    casting: CastingWrappers,
    casts: Option<Res<Messages<CastRequest>>>,
    attacks: Option<Res<Messages<AttackOrder>>>,
    mut cast_cursor: Local<MessageCursor<CastRequest>>,
    mut attack_cursor: Local<MessageCursor<AttackOrder>>,
    mut orders: MessageWriter<PlayerMoveOrder>,
) {
    // Drain both cursors every frame so only commands issued while holding
    // count as "newer".
    let newer_cast = casts.is_some_and(|m| cast_cursor.read(&m).count() > 0);
    let newer_attack = attacks.is_some_and(|m| attack_cursor.read(&m).count() > 0);
    if !held.is_holding() {
        return;
    }
    if newer_cast || newer_attack {
        debug!("player: held move dropped — a newer command replaced it");
        held.clear();
        return;
    }
    let free = !player_mid_cast(&players, &children, &casting);
    if let Some(destination) = held.take_due(free, time.elapsed_secs_f64()) {
        debug!("player: cast ended — releasing the held move order");
        orders.write(PlayerMoveOrder(destination));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_click_waits_for_the_body() {
        let mut held = HeldMoveOrder::default();
        held.hold(Vec3::X, 10.0);
        assert_eq!(held.take_due(false, 11.0), None);
        assert!(held.is_holding());
        assert_eq!(held.take_due(true, 11.5), Some(Vec3::X));
        assert!(!held.is_holding());
    }

    #[test]
    fn a_newer_click_replaces_the_held_one() {
        let mut held = HeldMoveOrder::default();
        held.hold(Vec3::X, 10.0);
        held.hold(Vec3::Z, 10.2);
        assert_eq!(held.take_due(true, 10.3), Some(Vec3::Z));
    }

    #[test]
    fn a_stuck_body_releases_the_click_after_the_bound() {
        let mut held = HeldMoveOrder::default();
        held.hold(Vec3::X, 10.0);
        assert_eq!(held.take_due(false, 15.9), None);
        assert_eq!(held.take_due(false, 16.0), Some(Vec3::X));
    }
}
