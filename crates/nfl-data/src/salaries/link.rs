use nfl_model::{NflPlayerId, SeasonWeek};

use super::{ListedId, ListedPlayer, player_link};
use crate::store::player_link::save_link;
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
        listed_id: &ListedId,
        gsis_player_id: &NflPlayerId,
    ) -> Result<LinkOutcome, NflDataError> {
        let Some(nfl_player) = self.nfl_player_name(gsis_player_id).await? else {
            return Ok(LinkOutcome::UnknownPlayer("unknown GSIS player ID"));
        };
        let Some(listed_player) = self
            .week_salaries(season_week)
            .await?
            .into_iter()
            .filter_map(|salary| salary.player)
            .find(|player| player.id == *listed_id)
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

        let link = player_link(
            listed_id,
            gsis_player_id.0.clone(),
            espn_player_id.as_deref(),
        );
        if let Some(existing) = save_link(&self.store, &link).await? {
            let message = if existing.gsis_player_id != link.gsis_player_id {
                let holder = NflPlayerId(existing.gsis_player_id);
                let holder = self.nfl_player_name(&holder).await?.unwrap_or(holder.0);
                let listed = label(&listed_player);
                format!("The FanDuel player {listed} is already matched to {holder}.")
            } else {
                let holder = match (listed_id, existing.fd_player_id) {
                    (ListedId::Fanduel(_), Some(id)) => self.fanduel.player(id).await?.map_or_else(
                        || format!("with ID {id}"),
                        |player| format!("{} {} (ID {id})", player.first_name, player.last_name),
                    ),
                    _ => format!(
                        "with ESPN ID {}",
                        existing.espn_player_id.unwrap_or_default()
                    ),
                };
                format!("{nfl_player} is already matched to the FanDuel player {holder}.")
            };
            return Ok(LinkOutcome::AlreadyLinked(message));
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

/// The ID tells apart two players with one name.
fn label(player: &ListedPlayer) -> String {
    match &player.id {
        ListedId::Fanduel(id) => format!("{} (ID {id})", player.name),
        ListedId::Espn(id) => format!("{} (ESPN ID {id})", player.name),
    }
}
