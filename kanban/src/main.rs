mod db;
mod markdown;
mod model;
mod ui;

use std::process::ExitCode;

use clap::Parser;

/// Kanban boards for projects and their tickets, stored in `~/.config/onix/kanban.db`.
#[derive(Parser)]
#[command(version, about)]
struct Cli {}

fn main() -> ExitCode {
    Cli::parse();

    let path = db::default_path();
    let store = match db::Store::open(&path) {
        Ok(store) => store,
        Err(e) => {
            eprintln!("error: {}: {e}", path.display());
            return ExitCode::FAILURE;
        }
    };

    match ui::run(store) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
