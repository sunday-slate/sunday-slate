//! Records one or more games' Tank01 scoreboards and box scores, from shortly
//! before the first kickoff until the live poller's final follow-ups end, as a
//! capture folder.

use std::{path::PathBuf, process::ExitCode, time::Duration};

use anyhow::{Context, bail};
use clap::Parser;
use nfl_model::{LiveGame, LiveSlate, Season, SeasonWeek, TeamAbbr, Week, to_eastern};
use tank01_data::{
    CaptureWriter, PollEvent, ProviderOutcome, SlatePoller, Tank01Client, Tank01Config,
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::sync::mpsc;
use utils::Secret;

#[derive(Parser)]
#[command(about = "Capture live games' Tank01 box scores through the live poller")]
struct Args {
    /// A game as nflverse id, Tank01 id and RFC 3339 kickoff, comma-separated,
    /// e.g. 2026_15_SF_LAC,20261217_SF@LAC,2026-12-18T01:15:00Z. Repeat for
    /// each game; all must share one Eastern date.
    #[arg(long = "game", value_name = "GAME", required = true, value_parser = parse_game)]
    games: Vec<LiveGame>,

    /// Capture folder; must be absent or empty.
    #[arg(long)]
    out: PathBuf,

    /// Seconds between scoreboard and box-score requests.
    #[arg(long, default_value_t = 300, value_parser = clap::value_parser!(u64).range(1..=3600))]
    interval_secs: u64,

    /// Minutes before the first kickoff to start polling the scoreboard.
    #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(i64).range(0..=24 * 60))]
    lead_mins: i64,

    /// Hours after the last kickoff to stop even if a game never reports final.
    #[arg(long, default_value_t = 6, value_parser = clap::value_parser!(i64).range(1..=24))]
    max_hours: i64,
}

fn parse_game(value: &str) -> Result<LiveGame, String> {
    let [game_id, tank01_game_id, kickoff] = value.split(',').collect::<Vec<_>>()[..] else {
        return Err("expected GAME_ID,TANK01_GAME_ID,KICKOFF".into());
    };
    let kickoff = OffsetDateTime::parse(kickoff, &Rfc3339)
        .map_err(|error| format!("kickoff {kickoff:?}: {error}"))?;
    let [season, week, away, home] = game_id.split('_').collect::<Vec<_>>()[..] else {
        return Err(format!("game id {game_id:?} is not season_week_away_home"));
    };
    let no_week = |_| format!("game id {game_id:?} has no season and week");
    let team = |abbr: &str| {
        abbr.parse::<TeamAbbr>()
            .map_err(|_| format!("unknown team {abbr:?}"))
    };
    Ok(LiveGame {
        game_id: game_id.into(),
        tank01_game_id: tank01_game_id.into(),
        season_week: SeasonWeek {
            season: Season(season.parse().map_err(no_week)?),
            week: Week(week.parse().map_err(no_week)?),
        },
        kickoff: Some(kickoff),
        home_team: team(home)?,
        away_team: team(away)?,
    })
}

/// How long until `at`, or zero once it has passed.
fn until(at: OffsetDateTime) -> anyhow::Result<Duration> {
    Ok((at - OffsetDateTime::now_utc())
        .max(time::Duration::ZERO)
        .try_into()?)
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "tank01_capture=info,tank01_data=info".into()),
        )
        .init();
    match run(Args::parse()).await {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(2),
        Err(error) => {
            tracing::error!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

async fn run(args: Args) -> anyhow::Result<bool> {
    let kickoffs = || args.games.iter().filter_map(|game| game.kickoff);
    let first_kickoff = kickoffs().min().expect("clap requires --game");
    let last_kickoff = kickoffs().max().expect("clap requires --game");
    let date = to_eastern(first_kickoff).date();
    if kickoffs().any(|kickoff| to_eastern(kickoff).date() != date) {
        bail!("all games must kick off on the same Eastern date");
    }
    let deadline = last_kickoff + time::Duration::hours(args.max_hours);
    if deadline <= OffsetDateTime::now_utc() {
        bail!("the capture window closed at {deadline}");
    }
    let slate = LiveSlate {
        date,
        games: args.games.clone(),
    };
    // From the environment only: a command-line key would show in process listings.
    let api_key = std::env::var("SUNDAY_SLATE_TANK01_API_KEY")
        .context("SUNDAY_SLATE_TANK01_API_KEY is not set")?;
    let mut config = Tank01Config::new(Secret::new(api_key));
    config.poll_interval = Duration::from_secs(args.interval_secs);
    let client = Tank01Client::new(config)?;
    let writer = CaptureWriter::create(&args.out, &slate, args.interval_secs)
        .with_context(|| format!("creating capture folder {}", args.out.display()))?;

    let start = first_kickoff - time::Duration::minutes(args.lead_mins);
    tracing::info!(out = %args.out.display(), %start, "waiting to start polling");
    tokio::time::sleep(until(start)?).await;

    let (sender, mut receiver) = mpsc::channel(256);
    let (forward, forwarded) = mpsc::channel(256);
    let poller = SlatePoller::new(client, slate, sender)?;
    let writing = tokio::spawn(writer.consume(forwarded));
    let logging = tokio::spawn(async move {
        while let Some(event) = receiver.recv().await {
            log_event(&event);
            if forward.send(event).await.is_err() {
                break;
            }
        }
    });

    tokio::select! {
        result = poller.run() => {
            if let Err(error) = result {
                tracing::error!(%error, "poller stopped");
            }
        }
        _ = tokio::time::sleep(until(deadline)?) => {
            tracing::warn!(%deadline, "deadline reached before every game reported final");
        }
    }
    logging.await?;
    let report = writing.await??;
    tracing::info!(
        events = report.event_count,
        completed = report.completed,
        manifest = %report.manifest_path.display(),
        "capture finished"
    );
    Ok(report.completed)
}

fn log_event(event: &PollEvent) {
    match event {
        PollEvent::Scoreboard {
            sequence, response, ..
        } => match &response.outcome {
            ProviderOutcome::Value(scoreboard) => {
                let phases: Vec<String> = scoreboard
                    .games
                    .iter()
                    .map(|game| format!("{} {:?}", game.tank01_game_id, game.phase))
                    .collect();
                tracing::info!(sequence, status = ?response.http_status, ?phases, "scoreboard");
            }
            outcome => {
                tracing::warn!(sequence, status = ?response.http_status, ?outcome, "scoreboard")
            }
        },
        PollEvent::BoxScore {
            sequence,
            response,
            changed,
            play_by_play,
            ..
        } => match &response.outcome {
            ProviderOutcome::Value(snapshot) => tracing::info!(
                sequence,
                status = ?response.http_status,
                phase = ?snapshot.phase,
                period = snapshot.period.as_deref().unwrap_or(""),
                clock = snapshot.clock.as_deref().unwrap_or(""),
                away = ?snapshot.away_score,
                home = ?snapshot.home_score,
                players = snapshot.players.as_ref().map_or(0, Vec::len),
                changed,
                play_by_play,
                "box score"
            ),
            outcome => {
                tracing::warn!(sequence, status = ?response.http_status, ?outcome, "box score")
            }
        },
        PollEvent::RunFinished { sequence, reason } => {
            tracing::info!(sequence, ?reason, "run finished")
        }
    }
}
