//! Own armies on the map: drawn from the API's army list and gliding along their march by the server's clock.

use bevy::prelude::*;
use tol_model::ArmyStatus;

use crate::{api::Session, art, world::tile_pos};

/// Which army (the server's id) a drawn army sprite is.
#[derive(Component)]
pub struct ArmyTag(pub String);

pub struct ArmiesPlugin;

impl Plugin for ArmiesPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, glide);
    }
}

/// Move marching armies between their tiles in step with `departed_at` .. `arrives_at`.
fn glide(session: Res<Session>, mut sprites: Query<(&ArmyTag, &mut Transform)>) {
    let now = session.state.server_now();
    for (tag, mut transform) in &mut sprites {
        let Some(army) = session
            .state
            .armies
            .iter()
            .find(|a| a.id.to_string() == tag.0)
        else {
            continue;
        };
        let from = tile_pos((army.q, army.r));
        let pos = match (
            army.status,
            &army.destination,
            army.departed_at,
            army.arrives_at,
        ) {
            (ArmyStatus::Moving, Some(dest), Some(from_t), Some(to_t)) => {
                let total = (to_t - from_t).num_milliseconds().max(1) as f32;
                let t = (((now - from_t).num_milliseconds() as f32) / total).clamp(0.0, 1.0);
                from.lerp(tile_pos((dest.q, dest.r)), t)
            }
            _ => from,
        };
        transform.translation = Vec3::new(pos.x, pos.y, art::depth(pos.y));
    }
}
