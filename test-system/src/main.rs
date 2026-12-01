//! Run a ClockBound system test, selected by subcommand.
use clap::Parser;
use test_system::command::{
    Commands, cbctl_sources, cbctl_status, cbctl_waitsync, configuration, log_schema, runtime_demo,
    shmv3_error_bound_validation, system_clock, v2_client, v2_client_migration, v3_client,
};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::filter::LevelFilter;

/// Tests that run against a ClockBound daemon through its client and system interfaces.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    init_tracing();
    // Tests that stop chronyd or move the clock restore the host in `Drop` guards, which run only
    // on unwind.
    if cfg!(panic = "abort") {
        anyhow::bail!(
            "this build aborts on panic, which would skip restoring the host if a test panics. \
             Build test-system with --profile test-release"
        );
    }
    match cli.command {
        Commands::CbctlSources(args) => cbctl_sources::run(&args),
        Commands::CbctlStatus(args) => cbctl_status::run(&args),
        Commands::CbctlWaitsync(args) => cbctl_waitsync::run(&args),
        Commands::Configuration(args) => configuration::run(&args),
        Commands::LogSchema(args) => log_schema::run(&args),
        Commands::Shmv3ErrorBoundValidation(args) => shmv3_error_bound_validation::run(&args),
        Commands::SystemClock(args) => system_clock::run(&args),
        Commands::RuntimeDemo(args) => runtime_demo::run(&args),
        Commands::V2Client(args) => v2_client::run(&args),
        Commands::V2ClientMigration => v2_client_migration::run(),
        Commands::V3Client(args) => v3_client::run(&args),
    }
}

/// Log to stderr at `info` unless `RUST_LOG` says otherwise.
fn init_tracing() {
    let filter = EnvFilter::builder()
        .with_default_directive(LevelFilter::DEBUG.into())
        .from_env_lossy();
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
}
