use anyhow::Result;
use autoskills::cli::{execute, Cli};
use clap::Parser;

fn main() -> Result<()> {
    let cli = Cli::parse();
    execute(cli)
}
