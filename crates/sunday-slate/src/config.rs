//! Settings resolve in order: built-in defaults, then an optional `config.toml`
//! in the working directory, then `SUNDAY_SLATE_*` environment variables.
//! Secrets come only from the environment, directly or through `*_FILE`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use serde::Deserialize;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::mail::transport::SmtpConfig;
use utils::Secret;

const CONFIG_FILE: &str = "config.toml";
const APP_DATABASE: &str = "sunday-slate.db";
const ENV_PREFIX: &str = "SUNDAY_SLATE_";
const DEFAULT_MAIL_FROM: &str = "Sunday Slate <no-reply@example.com>";

const SMTP_PASSWORD: &str = "SUNDAY_SLATE_SMTP_PASSWORD";
const TANK01_API_KEY: &str = "SUNDAY_SLATE_TANK01_API_KEY";
const SECRETS: [&str; 2] = [SMTP_PASSWORD, TANK01_API_KEY];

/// Removed config.toml keys that `storage_dir` replaces; the old environment
/// names are these in upper case.
const REPLACED_BY_STORAGE_DIR: [&str; 5] = [
    "database_url",
    "nflverse_database_url",
    "fanduel_database_url",
    "nfl_data_database_url",
    "media_dir",
];
/// Removed without a replacement, so it only warns.
const RETIRED_GITHUB_TOKEN: &str = "nflverse_github_token";

/// Set by the development scripts, not read by the server.
const TOOLING_VARS: [&str; 2] = ["PORT", "CONTAINER"];

#[derive(Debug, Clone)]
pub struct Config {
    pub bind_addr: String,
    pub base_url: String,
    pub mail_from: String,
    pub storage_dir: PathBuf,
    pub tank01_api_key: Option<Secret>,
    pub live_dev_feed: bool,
    pub live_dev_feed_tick_ms: u64,
    pub nflverse_sync_interval_secs: u64,
    pub season: u16,
    pub smtp: Option<SmtpConfig>,
    pub now_override: Option<OffsetDateTime>,
}

/// Non-secret settings as `config.toml` and the environment give them.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    base_url: Option<String>,
    bind_addr: Option<String>,
    storage_dir: Option<PathBuf>,
    mail_from: Option<String>,
    season: Option<u16>,
    nflverse_sync_interval_secs: Option<u64>,
    live_dev_feed: Option<bool>,
    live_dev_feed_tick_ms: Option<u64>,
    #[serde(default)]
    smtp: SmtpSettings,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct SmtpSettings {
    host: Option<String>,
    port: Option<u16>,
    username: Option<String>,
}

impl Settings {
    fn load(config_file: &Path, env: &BTreeMap<String, String>) -> anyhow::Result<Self> {
        let mut settings = match std::fs::read_to_string(config_file) {
            Ok(text) => {
                parse_file(&text).with_context(|| format!("reading {}", config_file.display()))?
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                reject_legacy_config_files(config_file)?;
                Settings::default()
            }
            Err(error) => {
                return Err(error).with_context(|| format!("reading {}", config_file.display()));
            }
        };
        apply_env(&mut settings, env)?;
        if let Some(dir) = &settings.storage_dir
            && dir.to_string_lossy().contains(['?', '#', '%'])
        {
            // The databases are opened by sqlite:// URL, where these characters mean something.
            bail!("storage_dir must not contain ?, # or %: {}", dir.display());
        }
        Ok(settings)
    }

    fn storage_dir(&self) -> PathBuf {
        self.storage_dir
            .clone()
            .unwrap_or_else(|| "./storage".into())
    }

    fn database_url(&self) -> String {
        sqlite_url(&self.storage_dir(), APP_DATABASE)
    }
}

impl Config {
    pub fn load() -> anyhow::Result<Self> {
        Self::from_sources(Path::new(CONFIG_FILE), &process_env()?)
    }

    /// For commands run outside the service, where the secrets `load` requires may be missing.
    pub fn load_database_url() -> anyhow::Result<String> {
        Ok(Settings::load(Path::new(CONFIG_FILE), &process_env()?)?.database_url())
    }

    fn from_sources(config_file: &Path, env: &BTreeMap<String, String>) -> anyhow::Result<Self> {
        let settings = Settings::load(config_file, env)?;
        let storage_dir = settings.storage_dir();
        let secret = |name| Secret::from_vars(name, |var| env.get(var).cloned());
        let smtp = smtp_config(settings.smtp, secret(SMTP_PASSWORD)?)?;
        let mail_from = match (settings.mail_from, &smtp) {
            (Some(from), _) => from,
            (None, Some(smtp)) => lettre::Address::from_str(&smtp.username)
                .map(|address| format!("Sunday Slate <{address}>"))
                .map_err(|_| {
                    anyhow!(
                        "mail_from is not set and the SMTP username is not an email address; \
                         set mail_from or SUNDAY_SLATE_MAIL_FROM"
                    )
                })?,
            (None, None) => DEFAULT_MAIL_FROM.to_owned(),
        };
        let now = env
            .get("SUNDAY_SLATE_NOW")
            .filter(|value| !value.is_empty())
            .map(|value| OffsetDateTime::parse(value, &Rfc3339))
            .transpose()
            .context("SUNDAY_SLATE_NOW")?;
        Ok(Self {
            bind_addr: settings
                .bind_addr
                .unwrap_or_else(|| "127.0.0.1:3000".into()),
            base_url: normalize_base_url(
                settings
                    .base_url
                    .as_deref()
                    .unwrap_or("http://localhost:3000"),
            ),
            mail_from,
            storage_dir,
            tank01_api_key: secret(TANK01_API_KEY)?,
            live_dev_feed: settings.live_dev_feed.unwrap_or(false),
            live_dev_feed_tick_ms: settings.live_dev_feed_tick_ms.unwrap_or(3000),
            nflverse_sync_interval_secs: settings.nflverse_sync_interval_secs.unwrap_or(3600),
            season: settings.season.unwrap_or_else(|| {
                nfl_model::Season::on(now.unwrap_or_else(OffsetDateTime::now_utc).date()).0
            }),
            smtp,
            now_override: now,
        })
    }

    pub fn database_url(&self) -> String {
        sqlite_url(&self.storage_dir, APP_DATABASE)
    }

    pub fn session_database_url(&self) -> String {
        sqlite_url(&self.storage_dir, "sunday-slate-sessions.db")
    }

    pub fn nflverse_database_url(&self) -> String {
        sqlite_url(&self.storage_dir, nfl_data::NFLVERSE_CACHE_FILE)
    }

    pub fn fanduel_database_url(&self) -> String {
        sqlite_url(&self.storage_dir, "fanduel-data.db")
    }

    pub fn nfl_data_database_url(&self) -> String {
        sqlite_url(&self.storage_dir, "nfl-data.db")
    }

    pub fn media_dir(&self) -> PathBuf {
        self.storage_dir.join("media")
    }

    pub fn now(&self) -> OffsetDateTime {
        self.now_override.unwrap_or_else(OffsetDateTime::now_utc)
    }

    /// Automatic nflverse-sync cadence, or None when disabled.
    pub fn nflverse_sync_interval(&self) -> Option<Duration> {
        (self.nflverse_sync_interval_secs > 0)
            .then(|| Duration::from_secs(self.nflverse_sync_interval_secs))
    }
}

fn process_env() -> anyhow::Result<BTreeMap<String, String>> {
    let mut env = BTreeMap::new();
    for (name, value) in std::env::vars_os() {
        let Some(name) = name
            .to_str()
            .filter(|name| name.to_ascii_uppercase().starts_with("SUNDAY_SLATE"))
        else {
            continue;
        };
        let value = value
            .into_string()
            .map_err(|_| anyhow!("{name} is not valid UTF-8"))?;
        env.insert(name.to_owned(), value);
    }
    Ok(env)
}

fn sqlite_url(storage_dir: &Path, file: &str) -> String {
    format!("sqlite://{}", storage_dir.join(file).display())
}

/// Older releases also read these; ignoring one would silently fall back to defaults.
fn reject_legacy_config_files(config_file: &Path) -> anyhow::Result<()> {
    for extension in ["json", "json5", "yaml", "yml", "ini", "ron"] {
        let legacy = config_file.with_extension(extension);
        if legacy.exists() {
            bail!(
                "{} is no longer read: move its settings to {}",
                legacy.display(),
                config_file.display()
            );
        }
    }
    Ok(())
}

fn parse_file(text: &str) -> anyhow::Result<Settings> {
    let mut table: toml::Table = toml::from_str(text).map_err(|e| syntax_error(text, &e))?;
    let mut problems = Vec::new();
    for key in REPLACED_BY_STORAGE_DIR {
        if table.contains_key(key) {
            problems.push(format!(
                "`{key}` was removed: set `storage_dir` {STORAGE_DIR_HINT}"
            ));
        }
    }
    if table.remove(RETIRED_GITHUB_TOKEN).is_some() {
        tracing::warn!("`{RETIRED_GITHUB_TOKEN}` in config.toml is no longer needed; remove it");
    }
    if table.contains_key("tank01_api_key") {
        problems.push(secret_in_file("tank01_api_key", TANK01_API_KEY));
    }
    if table
        .get("smtp")
        .and_then(toml::Value::as_table)
        .is_some_and(|smtp| smtp.contains_key("password"))
    {
        problems.push(secret_in_file("smtp.password", SMTP_PASSWORD));
    }
    if !problems.is_empty() {
        bail!(problems.join("\n"));
    }
    Ok(table.try_into()?)
}

/// The parser's own message quotes the offending line, which may hold a secret.
fn syntax_error(text: &str, error: &toml::de::Error) -> anyhow::Error {
    match error.span() {
        Some(span) => {
            let line = text[..span.start].matches('\n').count() + 1;
            anyhow!("line {line}: {}", error.message())
        }
        None => anyhow!("{}", error.message()),
    }
}

const STORAGE_DIR_HINT: &str = "to the folder that holds the databases";

fn secret_in_file(key: &str, var: &str) -> String {
    format!("`{key}` is a secret and does not belong in config.toml: set {var} or {var}_FILE")
}

fn apply_env(settings: &mut Settings, env: &BTreeMap<String, String>) -> anyhow::Result<()> {
    let mut problems = Vec::new();
    for (name, value) in env {
        let upper = name.to_ascii_uppercase();
        // The old loader matched names in any case.
        if let Some(old) = upper.strip_prefix("SUNDAY_SLATE__") {
            match old_env_replacement(old) {
                Some(replacement) => {
                    problems.push(format!("{name} was renamed: use {replacement}"))
                }
                None => tracing::warn!("{name} is no longer needed; remove it"),
            }
            continue;
        }
        if *name != upper {
            if upper.starts_with(ENV_PREFIX) {
                problems.push(format!("{name}: settings are upper case, such as {upper}"));
            }
            continue;
        }
        let Some(key) = name.strip_prefix(ENV_PREFIX) else {
            continue;
        };
        let secret = name.strip_suffix("_FILE").unwrap_or(name);
        if SECRETS.contains(&secret) || key == "NOW" {
            continue;
        }
        let Some(set) = setter(key) else {
            problems.push(format!("{name}: not a Sunday Slate setting"));
            continue;
        };
        if value.is_empty() {
            continue;
        }
        if let Err(error) = set(settings, value) {
            problems.push(format!("{name}: {error}"));
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        bail!(problems.join("\n"))
    }
}

type Setter = fn(&mut Settings, &str) -> Result<(), String>;

/// Applies one `SUNDAY_SLATE_<key>` variable, or None for an unknown key.
fn setter(key: &str) -> Option<Setter> {
    let set: Setter = match key {
        "BASE_URL" => |s, v| {
            s.base_url = Some(v.to_owned());
            Ok(())
        },
        "BIND_ADDR" => |s, v| {
            s.bind_addr = Some(v.to_owned());
            Ok(())
        },
        "STORAGE_DIR" => |s, v| {
            s.storage_dir = Some(v.into());
            Ok(())
        },
        "MAIL_FROM" => |s, v| {
            s.mail_from = Some(v.to_owned());
            Ok(())
        },
        "SEASON" => |s, v| {
            s.season = Some(parse_var(v)?);
            Ok(())
        },
        "NFLVERSE_SYNC_INTERVAL_SECS" => |s, v| {
            s.nflverse_sync_interval_secs = Some(parse_var(v)?);
            Ok(())
        },
        "LIVE_DEV_FEED" => |s, v| {
            s.live_dev_feed = Some(parse_var(v)?);
            Ok(())
        },
        "LIVE_DEV_FEED_TICK_MS" => |s, v| {
            s.live_dev_feed_tick_ms = Some(parse_var(v)?);
            Ok(())
        },
        "SMTP_HOST" => |s, v| {
            s.smtp.host = Some(v.to_owned());
            Ok(())
        },
        "SMTP_PORT" => |s, v| {
            s.smtp.port = Some(parse_var(v)?);
            Ok(())
        },
        "SMTP_USERNAME" => |s, v| {
            s.smtp.username = Some(v.to_owned());
            Ok(())
        },
        key if TOOLING_VARS.contains(&key) => |_, _| Ok(()),
        _ => return None,
    };
    Some(set)
}

fn parse_var<T: FromStr<Err: std::fmt::Display>>(value: &str) -> Result<T, String> {
    value.parse().map_err(|e: T::Err| e.to_string())
}

/// The new name for a removed `SUNDAY_SLATE__*` variable, or None if the setting
/// is gone without a replacement.
fn old_env_replacement(old: &str) -> Option<String> {
    let key = old.to_ascii_lowercase();
    if key == RETIRED_GITHUB_TOKEN {
        None
    } else if REPLACED_BY_STORAGE_DIR.contains(&key.as_str()) {
        Some(format!("SUNDAY_SLATE_STORAGE_DIR, set {STORAGE_DIR_HINT}"))
    } else {
        Some(format!("{ENV_PREFIX}{}", old.replace("__", "_")))
    }
}

fn smtp_config(smtp: SmtpSettings, password: Option<Secret>) -> anyhow::Result<Option<SmtpConfig>> {
    let Some(host) = smtp.host else {
        if smtp.port.is_some() || smtp.username.is_some() || password.is_some() {
            bail!(
                "SMTP settings are present but the SMTP host is not: set smtp.host or SUNDAY_SLATE_SMTP_HOST"
            );
        }
        return Ok(None);
    };
    let username = smtp
        .username
        .context("smtp.host is set but the SMTP username is not: set smtp.username or SUNDAY_SLATE_SMTP_USERNAME")?;
    let password = password.with_context(|| {
        format!("smtp.host is set but the SMTP password is not: set {SMTP_PASSWORD} or {SMTP_PASSWORD}_FILE")
    })?;
    Ok(Some(SmtpConfig {
        host,
        port: smtp.port.unwrap_or(587),
        username,
        password,
    }))
}

fn normalize_base_url(url: &str) -> String {
    url.trim_end_matches('/').to_string()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    use time::macros::datetime;

    use super::{Config, Settings};

    fn env(vars: &[(&str, &str)]) -> BTreeMap<String, String> {
        vars.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn load(file: Option<&str>, vars: &[(&str, &str)]) -> anyhow::Result<Config> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        if let Some(text) = file {
            std::fs::write(&path, text).unwrap();
        }
        Config::from_sources(&path, &env(vars))
    }

    fn error(file: Option<&str>, vars: &[(&str, &str)]) -> String {
        format!("{:#}", load(file, vars).unwrap_err())
    }

    #[test]
    fn defaults_need_no_configuration() {
        let cfg = load(None, &[("SUNDAY_SLATE_NOW", "2026-12-16T12:00:00Z")]).unwrap();
        assert_eq!(cfg.bind_addr, "127.0.0.1:3000");
        assert_eq!(cfg.base_url, "http://localhost:3000");
        assert_eq!(cfg.storage_dir, PathBuf::from("./storage"));
        assert_eq!(cfg.database_url(), "sqlite://./storage/sunday-slate.db");
        assert_eq!(
            cfg.session_database_url(),
            "sqlite://./storage/sunday-slate-sessions.db"
        );
        assert_eq!(
            cfg.nflverse_database_url(),
            "sqlite://./storage/nflverse-cache.db"
        );
        assert_eq!(
            cfg.fanduel_database_url(),
            "sqlite://./storage/fanduel-data.db"
        );
        assert_eq!(
            cfg.nfl_data_database_url(),
            "sqlite://./storage/nfl-data.db"
        );
        assert_eq!(cfg.media_dir(), Path::new("./storage/media"));
        assert_eq!(
            cfg.nflverse_sync_interval(),
            Some(std::time::Duration::from_secs(3600))
        );
        assert_eq!(cfg.season, 2026);
        assert_eq!(cfg.now(), datetime!(2026-12-16 12:00 UTC));
        assert!(cfg.smtp.is_none());
        assert!(cfg.tank01_api_key.is_none());
    }

    #[test]
    fn environment_overrides_file_which_overrides_defaults() {
        let file = r#"
            base_url = "https://slate.example.com/"
            bind_addr = "0.0.0.0:8080"
            storage_dir = "/srv/slate"
            season = 2024
            nflverse_sync_interval_secs = 0
            [smtp]
            host = "smtp.example.com"
            username = "file-user@example.com"
        "#;
        let cfg = load(
            Some(file),
            &[
                ("SUNDAY_SLATE_BIND_ADDR", "127.0.0.1:9000"),
                ("SUNDAY_SLATE_SEASON", "2025"),
                ("SUNDAY_SLATE_SMTP_PORT", "465"),
                ("SUNDAY_SLATE_SMTP_PASSWORD", "smtp-sentinel"),
                ("SUNDAY_SLATE_TANK01_API_KEY", "tank01-sentinel"),
                ("SUNDAY_SLATE_PORT", "3000"),
            ],
        )
        .unwrap();
        assert_eq!(cfg.base_url, "https://slate.example.com");
        assert_eq!(cfg.bind_addr, "127.0.0.1:9000");
        assert_eq!(cfg.database_url(), "sqlite:///srv/slate/sunday-slate.db");
        assert_eq!(cfg.season, 2025);
        assert_eq!(cfg.nflverse_sync_interval(), None);
        let smtp = cfg.smtp.as_ref().unwrap();
        assert_eq!((smtp.host.as_str(), smtp.port), ("smtp.example.com", 465));
        assert_eq!(smtp.password.expose(), "smtp-sentinel");
        assert_eq!(cfg.mail_from, "Sunday Slate <file-user@example.com>");
        assert_eq!(
            cfg.tank01_api_key.as_ref().unwrap().expose(),
            "tank01-sentinel"
        );
        let debug = format!("{cfg:?}");
        assert!(!debug.contains("sentinel"));
    }

    #[test]
    fn database_url_loads_without_the_smtp_password() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "storage_dir = \"/srv/slate\"\n[smtp]\nhost = \"smtp.example.com\"",
        )
        .unwrap();
        assert_eq!(
            Settings::load(&path, &env(&[])).unwrap().database_url(),
            "sqlite:///srv/slate/sunday-slate.db"
        );
    }

    #[test]
    fn example_config_loads_with_every_setting_uncommented() {
        let example = include_str!("../../../config.example.toml");
        let uncommented: String = example
            .lines()
            .map(|line| match line.strip_prefix("# ") {
                Some(setting) if setting.contains(" = ") => setting,
                _ => line,
            })
            .map(|line| format!("{line}\n"))
            .collect();
        let cfg = load(
            Some(&uncommented),
            &[("SUNDAY_SLATE_SMTP_PASSWORD", "smtp-sentinel")],
        )
        .unwrap();
        assert_eq!(cfg.base_url, "https://slate.example.com");
        assert_eq!(cfg.smtp.unwrap().host, "smtp.example.com");
        assert_eq!(cfg.mail_from, "Sunday Slate <slate@example.com>");
        assert_eq!(cfg.nflverse_sync_interval_secs, 3600);
    }

    #[test]
    fn legacy_config_file_formats_fail_instead_of_being_ignored() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config.yaml"), "database_url: x").unwrap();
        let err = Config::from_sources(&dir.path().join("config.toml"), &env(&[])).unwrap_err();
        assert!(
            err.to_string().contains("config.yaml is no longer read"),
            "{err}"
        );
    }

    #[test]
    fn secrets_load_from_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tank01");
        std::fs::write(&path, "tank01-sentinel\n").unwrap();
        let cfg = load(
            None,
            &[("SUNDAY_SLATE_TANK01_API_KEY_FILE", path.to_str().unwrap())],
        )
        .unwrap();
        assert_eq!(cfg.tank01_api_key.unwrap().expose(), "tank01-sentinel");

        let err = error(
            None,
            &[
                ("SUNDAY_SLATE_TANK01_API_KEY", "tank01-sentinel"),
                ("SUNDAY_SLATE_TANK01_API_KEY_FILE", path.to_str().unwrap()),
            ],
        );
        assert!(err.contains("are both set"), "{err}");
        assert!(!err.contains("sentinel"), "{err}");
    }

    #[test]
    fn old_environment_names_fail_naming_the_replacement_without_the_value() {
        let err = error(
            None,
            &[
                ("SUNDAY_SLATE__SMTP__PASSWORD", "smtp-sentinel"),
                ("SUNDAY_SLATE__DATABASE_URL", "sqlite://old-sentinel.db"),
                ("sunday_slate__base_url", "https://old-sentinel.example"),
            ],
        );
        assert!(
            err.contains(
                "SUNDAY_SLATE__SMTP__PASSWORD was renamed: use SUNDAY_SLATE_SMTP_PASSWORD"
            ),
            "{err}"
        );
        assert!(
            err.contains("SUNDAY_SLATE__DATABASE_URL was renamed: use SUNDAY_SLATE_STORAGE_DIR"),
            "{err}"
        );
        assert!(err.contains("use SUNDAY_SLATE_BASE_URL"), "{err}");
        assert!(!err.contains("sentinel"), "{err}");
    }

    #[test]
    fn retired_github_token_only_warns() {
        let cfg = load(
            Some("nflverse_github_token = \"gh-sentinel\""),
            &[("SUNDAY_SLATE__NFLVERSE_GITHUB_TOKEN", "gh-sentinel")],
        );
        assert!(cfg.is_ok());
    }

    #[test]
    fn unknown_names_and_bad_values_fail() {
        let err = error(None, &[("SUNDAY_SLATE_BASEURL", "")]);
        assert!(
            err.contains("SUNDAY_SLATE_BASEURL: not a Sunday Slate setting"),
            "{err}"
        );
        let err = error(None, &[("SUNDAY_SLATE_STORAGE_DIR", "/srv/what?")]);
        assert!(err.contains("storage_dir must not contain"), "{err}");
        let err = error(
            Some("[smtp]\nhost = \"smtp.example.com\"\npassword = \"sentinel"),
            &[],
        );
        assert!(err.contains("line 3"), "{err}");
        assert!(!err.contains("sentinel"), "{err}");
        let err = error(None, &[("SUNDAY_SLATE_SEASON", "soon")]);
        assert!(err.contains("SUNDAY_SLATE_SEASON: invalid digit"), "{err}");
        let err = error(None, &[("SUNDAY_SLATE_NOW", "not-a-time")]);
        assert!(err.contains("SUNDAY_SLATE_NOW"), "{err}");
        let err = error(Some("bind_adr = \"0.0.0.0:80\""), &[]);
        assert!(err.contains("unknown field `bind_adr`"), "{err}");
    }

    #[test]
    fn removed_and_secret_file_keys_fail_naming_the_replacement() {
        let err = error(
            Some(
                "media_dir = \"/srv/media\"\ntank01_api_key = \"sentinel\"\n[smtp]\npassword = \"sentinel\"",
            ),
            &[],
        );
        assert!(
            err.contains("`media_dir` was removed: set `storage_dir`"),
            "{err}"
        );
        assert!(
            err.contains("set SUNDAY_SLATE_TANK01_API_KEY or SUNDAY_SLATE_TANK01_API_KEY_FILE"),
            "{err}"
        );
        assert!(err.contains("`smtp.password` is a secret"), "{err}");
        assert!(!err.contains("sentinel"), "{err}");
    }

    #[test]
    fn smtp_needs_host_username_and_password_together() {
        let err = error(None, &[("SUNDAY_SLATE_SMTP_PASSWORD", "x")]);
        assert!(err.contains("the SMTP host is not"), "{err}");
        let err = error(
            None,
            &[
                ("SUNDAY_SLATE_SMTP_HOST", "smtp.example.com"),
                ("SUNDAY_SLATE_SMTP_USERNAME", "apikey"),
            ],
        );
        assert!(err.contains("the SMTP password is not"), "{err}");
        let err = error(
            None,
            &[
                ("SUNDAY_SLATE_SMTP_HOST", "smtp.example.com"),
                ("SUNDAY_SLATE_SMTP_USERNAME", "apikey"),
                ("SUNDAY_SLATE_SMTP_PASSWORD", "x"),
            ],
        );
        assert!(err.contains("set mail_from"), "{err}");
    }
}
