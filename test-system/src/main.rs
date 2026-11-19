//! Run a ClockBound system test, selected by subcommand.
use clap::Parser;
use test_system::command::{
    Commands, cbctl_sources, cbctl_status, cbctl_waitsync, configuration, log_schema,
    shmv3_error_bound_validation, system_clock, v2_client, v3_client,
};

/// Tests that run against a ClockBound daemon through its client and system interfaces.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

fn main() {
    let cli = Cli::parse();
    match cli.command {
        Commands::CbctlSources(args) => cbctl_sources::run(&args),
        Commands::CbctlStatus(args) => cbctl_status::run(&args),
        Commands::CbctlWaitsync(args) => cbctl_waitsync::run(&args),
        Commands::Configuration(args) => configuration::run(&args),
        Commands::LogSchema(args) => log_schema::run(&args),
        Commands::Shmv3ErrorBoundValidation(args) => shmv3_error_bound_validation::run(&args),
        Commands::SystemClock(args) => system_clock::run(&args),
        Commands::V2Client => v2_client::run(),
        Commands::V3Client(args) => v3_client::run(&args),
    }
}
