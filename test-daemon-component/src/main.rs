//! Run a ClockBound daemon component test, selected by subcommand.
use clap::Parser;
use test_daemon_component::command::{
    Commands, adjust_clock, amazon_time_sync, ntp_socket, ntp_source, phc, pool, vmclock,
};

/// Tests that exercise ClockBound daemon components in-process.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

fn main() {
    let cli = Cli::parse();
    match cli.command {
        Commands::AdjustClock => block_on(adjust_clock::run()),
        Commands::AmazonTimeSync => block_on(amazon_time_sync::run()),
        Commands::NtpSocket => block_on(ntp_socket::run()),
        Commands::NtpSource => block_on(ntp_source::run()),
        Commands::Phc => block_on(phc::run()),
        Commands::Pool(args) => block_on(pool::run(args)),
        Commands::Vmclock => block_on(vmclock::run()),
    }
}

/// Drive `future` to completion on a current-thread tokio runtime.
fn block_on<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("failed to build the tokio runtime")
        .block_on(future)
}
