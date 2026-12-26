//! `move-data`: copies this service's SQLite database into PostgreSQL and compares both.
use std::path::PathBuf;

#[derive(clap::Args)]
pub struct Options {
    /// The folder with connect.sqlite (and master.key, unless CONNECT_MASTER_KEY is set).
    #[arg(long, value_name = "FOLDER")]
    pub from: PathBuf,
    /// Only read and check the old database. Changes nothing and needs no DATABASE_URL.
    #[arg(long)]
    pub check: bool,
}

pub fn run(options: Options) -> anyhow::Result<()> {
    let _ = (options.from, options.check);
    anyhow::bail!("move-data is not written yet")
}
