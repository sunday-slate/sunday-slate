export DATABASE_FILE := "./storage/sunday-slate.db"
export DATABASE_URL := "sqlite://./storage/sunday-slate.db"

export NFLVERSE_DATABASE_FILE := "./storage/nflverse-cache.db"
# Not exported: nfl-sync rejects the retired NFLVERSE_DATABASE_URL variable.
NFLVERSE_DATABASE_URL := "sqlite://./storage/nflverse-cache.db"

export FANDUEL_DATABASE_FILE := "./storage/fanduel-data.db"
export FANDUEL_DATABASE_URL := "sqlite://./storage/fanduel-data.db"

export NFL_DATA_DATABASE_FILE := "./storage/nfl-data.db"
export NFL_DATA_DATABASE_URL := "sqlite://./storage/nfl-data.db"

export SQLX_OFFLINE := "true"

# List recipes
default:
    @just --list

# Binds 0.0.0.0:3000 and prints the LAN URL so a phone on the local network can
# reach it; an optional PORT moves the port, e.g. `just dev 4000`. Secrets come
# from the environment; see docs/configuration.md.
#
# Run the dev server and CSS watcher (bacon rebuilds on Rust/template changes).
[group('dev')]
dev PORT=env("SUNDAY_SLATE_PORT", ""):
    @scripts/dev.sh {{PORT}}

# Run the server without bacon's TUI.
[group('dev')]
serve PORT=env("SUNDAY_SLATE_PORT", "3000"):
    @scripts/dev.sh {{PORT}} --no-bacon

# One-shot stylesheet build (for CI / one-offs; dev and release builds do this automatically)
[group('dev')]
css:
    tailwindcss -i crates/sunday-slate/styles/input.css -o crates/sunday-slate/assets/static/css/app.css --minify
    tailwindcss -i crates/nfl-data/src/web/styles/input.css -o crates/nfl-data/src/web/assets/static/css/admin.css --minify

# Re-download vendored frontend assets (htmx, Alpine, Geist, Phosphor, DaisyUI)
[group('dev')]
fetch-assets:
    ./scripts/fetch-assets.sh

# Live-reload docs preview at http://localhost:8000.
[group('docs')]
docs:
    mkdocs serve -f .config/mkdocs.yml

# One-shot docs build; mirrors CI (mkdocs build --strict).
[group('docs')]
docs-build:
    mkdocs build --strict -f .config/mkdocs.yml

# Build API docs for every workspace crate, without dependency docs, and open them.
[group('docs')]
rustdoc:
    cargo doc --workspace --no-deps --open

# Run all tests
[group('check')]
test *name:
    cargo test --workspace {{name}}

# Check formatting and lints (CI-equivalent)
[group('check')]
lint:
    cargo fmt --all -- --check
    cargo clippy --workspace --all-targets -- -D warnings

# Auto-fix formatting and clippy suggestions
[group('check')]
fix:
    cargo fmt --all
    cargo clippy --workspace --all-targets --fix --allow-dirty --allow-staged

# Check TAG (e.g. v0.2.0) against the workspace version and CHANGELOG.md, then print its release notes.
[group('release')]
[positional-arguments]
release-notes TAG:
    scripts/release_notes.py "$1"

# Test the release notes script
[group('release')]
test-scripts:
    python3 -m unittest discover -s scripts -p 'test_*.py'

# Refresh the sqlx offline query cache (consolidated at the workspace-root .sqlx).
[group('db')]
sqlx-cache:
    cargo sqlx prepare --workspace


# Run migrations for the application, nflverse, FanDuel, and NFL data stores; create DBs if missing.
[group('db')]
db-migrate:
    mkdir -p storage
    touch $DATABASE_FILE
    cargo sqlx migrate run --source crates/sunday-slate/migrations
    touch $NFLVERSE_DATABASE_FILE
    DATABASE_URL="{{NFLVERSE_DATABASE_URL}}" cargo sqlx migrate run --source crates/nflverse-data/migrations
    touch $FANDUEL_DATABASE_FILE
    DATABASE_URL="$FANDUEL_DATABASE_URL" cargo sqlx migrate run --source crates/fanduel-data/migrations
    touch $NFL_DATA_DATABASE_FILE
    DATABASE_URL="$NFL_DATA_DATABASE_URL" cargo sqlx migrate run --source crates/nfl-data/migrations

# Browse application, nflverse, FanDuel, and NFL data DBs in Datasette (read-only).
[group('db')]
db-browser:
    uvx datasette serve --crossdb $DATABASE_FILE $NFLVERSE_DATABASE_FILE $FANDUEL_DATABASE_FILE $NFL_DATA_DATABASE_FILE

# Fetch the latest nflverse data into storage/nflverse-cache.db (the server also refreshes it hourly)
[group('nfl')]
nfl-sync *ARGS:
    cargo run -p nflverse-data --bin nfl-sync -- {{ARGS}}

# Polls every 5 minutes from 10 minutes before the first kickoff until every
# game's final follow-ups; repeat --game for each game on one Eastern date, e.g.
# `just tank01-capture 2026_15_SF_LAC --game 2026_15_SF_LAC,20261217_SF@LAC,2026-12-18T01:15:00Z`
#
# Record Tank01 box scores through the live poller into storage/captures/NAME-<time>/.
[group('nfl')]
tank01-capture NAME *ARGS:
    cargo run -p tank01-data --bin tank01-capture -- --out "storage/captures/{{NAME}}-$(date -u +%Y%m%dT%H%M%SZ)" {{ARGS}}

# Update dependencies and run tests
[group('deps')]
update-deps: && test
    cargo update

# Show outdated dependencies
[group('deps')]
outdated:
    cargo outdated --workspace --root-deps-only

# Check licenses and advisories
[group('deps')]
deny:
    cargo deny check

# Find unused dependencies
[group('deps')]
machete:
    cargo machete
