use nfl_model::{NflPlayerId, SeasonWeek};

use crate::store::player_link::{self, PlayerLink};
use crate::{NflData, NflDataError};

pub(crate) enum LinkOutcome {
    Linked,
    PublicationFailed,
    UnknownPlayer(&'static str),
    /// Either player already has another link; the message names its holder.
    AlreadyLinked(String),
}

impl NflData {
    /// The link applies to every week, not only `season_week`.
    pub(crate) async fn link_player(
        &self,
        season_week: SeasonWeek,
        fd_player_id: u32,
        gsis_player_id: &NflPlayerId,
    ) -> Result<LinkOutcome, NflDataError> {
        let Some(nfl_player) = self.nfl_player_name(gsis_player_id).await? else {
            return Ok(LinkOutcome::UnknownPlayer("unknown GSIS player ID"));
        };
        let Some(fanduel_player) = self
            .fanduel
            .salaried_players_for(season_week)
            .await?
            .into_iter()
            .filter_map(|salary| salary.player)
            .find(|player| player.id == fd_player_id)
        else {
            return Ok(LinkOutcome::UnknownPlayer(
                "the FanDuel player has no salary in this week",
            ));
        };
        let espn_player_id = self
            .nflverse
            .players_by_gsis(std::slice::from_ref(gsis_player_id))
            .await?
            .remove(gsis_player_id.as_ref())
            .and_then(|player| player.espn_id);

        let link = PlayerLink {
            fd_player_id,
            gsis_player_id: gsis_player_id.0.clone(),
            espn_player_id,
        };
        let stored = player_link::save_link(&self.store, &link).await?;
        if stored.fd_player_id != fd_player_id {
            let holder = self.fanduel.player(stored.fd_player_id).await?.map_or_else(
                || format!("with ID {}", stored.fd_player_id),
                |player| fanduel_player_label(&player),
            );
            return Ok(LinkOutcome::AlreadyLinked(format!(
                "{nfl_player} is already linked to the FanDuel player {holder}."
            )));
        }
        if stored.gsis_player_id != link.gsis_player_id {
            let holder = NflPlayerId(stored.gsis_player_id);
            let holder = self.nfl_player_name(&holder).await?.unwrap_or(holder.0);
            return Ok(LinkOutcome::AlreadyLinked(format!(
                "The FanDuel player {} is already linked to {holder}.",
                fanduel_player_label(&fanduel_player)
            )));
        }
        self.store_missing_roster_ids().await?;
        Ok(match self.rebuild_snapshot().await {
            Ok(()) => LinkOutcome::Linked,
            Err(_) => LinkOutcome::PublicationFailed,
        })
    }

    async fn nfl_player_name(&self, id: &NflPlayerId) -> Result<Option<String>, NflDataError> {
        let mut identities = self.identify(std::slice::from_ref(id)).await?;
        Ok(identities.remove(id).map(|identity| identity.name))
    }
}

/// The ID tells apart two FanDuel players with one name.
fn fanduel_player_label(player: &fanduel_data::Player) -> String {
    format!(
        "{} {} (ID {})",
        player.first_name, player.last_name, player.id
    )
}
