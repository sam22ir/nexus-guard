//! `nexus`: with no argument the control panel, with `serve` the MCP server.

use std::process::ExitCode;

use nexus_app::cli::{self, Command, USAGE};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match cli::parse(&args) {
        Command::Serve => match nexus_app::serve::run_server() {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("nexus: {message}");
                ExitCode::FAILURE
            }
        },
        Command::Panel(options) => match nexus_app::ui::run(options) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("nexus: {message}");
                ExitCode::FAILURE
            }
        },
        Command::Help => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Command::Usage(why) => {
            eprintln!("nexus: {why}\n{USAGE}");
            ExitCode::from(2)
        }
    }
}
