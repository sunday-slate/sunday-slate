use anyhow::Context;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("healthcheck") => {
            return sunday_slate::health::probe(&sunday_slate::Config::load()?.bind_addr).await;
        }
        Some("reset-password") => {
            let email = args
                .next()
                .context("usage: sunday-slate reset-password EMAIL")?;
            let database_url = sunday_slate::Config::load_database_url()?;
            return sunday_slate::auth::reset_command::run(
                &database_url,
                &email,
                rpassword::prompt_password,
            )
            .await;
        }
        _ => {}
    }

    sunday_slate::init_tracing()?;

    let config = match sunday_slate::Config::load() {
        Ok(config) => config,
        Err(error) => {
            tracing::error!(stage = "load_config", error = ?error, "startup failed");
            return Err(error);
        }
    };
    let bind_addr = config.bind_addr.clone();
    let app = match sunday_slate::App::build(config).await {
        Ok(app) => app,
        Err(error) => {
            tracing::error!(stage = "build_app", error = ?error, "startup failed");
            return Err(error);
        }
    };

    if let Err(error) = app.serve(&bind_addr).await {
        tracing::error!(stage = "serve", error = ?error, "server failed");
        return Err(error);
    }
    Ok(())
}
