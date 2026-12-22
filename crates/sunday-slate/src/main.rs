#[tokio::main]
async fn main() -> anyhow::Result<()> {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "healthcheck")
    {
        return sunday_slate::health::probe(&sunday_slate::Config::load()?.bind_addr).await;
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
