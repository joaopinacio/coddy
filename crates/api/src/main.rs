use std::time::Duration;

use api::config::Config;
use api::server::Shutdown;
use github_auth_github::GithubUrls;
use jobs::handler::JobRegistry;
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let config = Config::from_source(|key| std::env::var(key).ok())?;
    platform::telemetry::init(&config.log_filter)?;
    let pool = platform::db::connect(&config.database_url, 10, Duration::from_secs(3)).await?;
    api::migrate(&pool).await?;
    let urls = GithubUrls::github_com();
    let github_api_url = urls.api.clone();
    let github = api::github_auth(
        pool.clone(),
        &config.secret_key,
        config.github_client_id,
        urls,
    )?;
    let poller = tokio::spawn(api::poll_github_login(github.clone()));
    let cache = std::sync::Arc::new(api::repo_cache(
        github.clone(),
        config.repo_cache_dir,
        config.git_timeout,
    )?);
    let snapshots = api::snapshots(
        cache.clone(),
        config.snapshot_dir.clone(),
        config.snapshot_limits,
        config.git_timeout,
    );
    api::sweep_snapshots(&snapshots, config.snapshot_max_age).await;
    let snapshots = std::sync::Arc::new(snapshots);
    let tasks = api::task_service(pool.clone(), config.task_lease)?;
    let registry = api::register_clone_job(JobRegistry::new(), cache.clone());
    let registry = api::register_review_job(
        registry,
        api::review_job(
            pool.clone(),
            cache,
            snapshots.clone(),
            tasks.clone(),
            config.review.clone(),
        ),
    );
    let registry = api::register_poll_job(
        registry,
        api::poll_job(
            pool.clone(),
            api::github_client(github.clone(), github_api_url.clone())?,
        ),
    );
    let worker = api::worker(
        pool.clone(),
        registry,
        api::worker_config(config.worker_concurrency, config.git_timeout),
    );
    let planner = api::poll_planner(pool.clone());
    let reconciler = api::review_reconciler(
        pool.clone(),
        snapshots,
        tasks.clone(),
        config.snapshot_dir,
        config.review,
    );
    let runner_app = api::runner_app(tasks, config.runner_token, Duration::from_secs(10));
    let runner_listener = TcpListener::bind(&config.runner_address).await?;
    let app = api::app(
        pool,
        github,
        github_api_url,
        config.api_token,
        Duration::from_secs(10),
    )?;
    let listener = TcpListener::bind(&config.address).await?;
    let shutdown = Shutdown::on_signals()?;
    let working = tokio::spawn({
        let stop = shutdown.signal();
        async move { worker.run(stop).await }
    });
    let scheduling = tokio::spawn(api::run_poll_scheduler(
        planner,
        config.poll_interval,
        shutdown.signal(),
    ));
    let reconciling = tokio::spawn(api::run_review_reconciler(
        reconciler,
        config.review_reconcile_interval,
        shutdown.signal(),
    ));
    let serving_runners = tokio::spawn(api::server::serve(
        runner_listener,
        runner_app,
        shutdown.signal(),
    ));
    let served = api::server::serve(listener, app, shutdown.signal()).await;
    shutdown.trigger();
    let served_runners = serving_runners.await;
    let drained = working.await;
    let scheduled = scheduling.await;
    let reconciled = reconciling.await;
    poller.abort();
    served?;
    served_runners??;
    drained?;
    scheduled?;
    reconciled?;
    Ok(())
}
