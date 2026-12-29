use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};
use tracing_subscriber::EnvFilter;
use veloway_cli::commands::{
    cmd_catalog_download, cmd_catalog_list, cmd_from_youtube, cmd_import_gpx, cmd_import_rlv,
    cmd_list, cmd_optimize_video, cmd_seed_demo,
};
use veloway_cli::resolve_data_dir;
use veloway_cli::server::{run_server, ServerConfig};

#[derive(Debug, Parser)]
#[command(
    name = "veloway-cli",
    version,
    about = "Outil CLI et serveur local pour Veloway"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    List {
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
    SeedDemo {
        #[arg(long)]
        data_dir: Option<PathBuf>,
        #[arg(long)]
        offline: bool,
    },
    ImportGpx {
        #[arg(long)]
        gpx: PathBuf,
        #[arg(long)]
        name: String,
        #[arg(long, default_value = "France")]
        region: String,
        #[arg(long, default_value = "FR")]
        country: String,
        #[arg(long)]
        panoramax: bool,
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
    ImportRlv {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long)]
        name: String,
        #[arg(long, default_value = "France")]
        region: String,
        #[arg(long, default_value = "FR")]
        country: String,
        #[arg(long)]
        transcode_h264: bool,
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
    FromYoutube {
        #[arg(long)]
        url: String,
        #[arg(long)]
        gpx: PathBuf,
        #[arg(long)]
        name: String,
        #[arg(long, default_value = "France")]
        region: String,
        #[arg(long, default_value = "FR")]
        country: String,
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
    Catalog {
        #[command(subcommand)]
        action: CatalogCommands,
    },
    OptimizeVideo {
        route_id: String,
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
    Serve {
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long, default_value_t = 3847)]
        port: u16,
        #[arg(long)]
        data_dir: Option<PathBuf>,
        #[arg(long)]
        simulator: bool,
        #[arg(long)]
        static_dir: Option<PathBuf>,
        #[arg(long)]
        no_preload: bool,
    },
}

#[derive(Debug, Subcommand)]
enum CatalogCommands {
    List {
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
    Download {
        id: String,
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();

    match cli.command {
        Commands::List { data_dir } => {
            cmd_list(&resolve_data_dir(data_dir))?;
        }
        Commands::SeedDemo { data_dir, offline } => {
            cmd_seed_demo(&resolve_data_dir(data_dir), offline).await?;
        }
        Commands::ImportGpx {
            gpx,
            name,
            region,
            country,
            panoramax,
            data_dir,
        } => {
            cmd_import_gpx(
                &resolve_data_dir(data_dir),
                &gpx,
                &name,
                &region,
                &country,
                panoramax,
            )
            .await?;
        }
        Commands::ImportRlv {
            dir,
            name,
            region,
            country,
            transcode_h264,
            data_dir,
        } => {
            cmd_import_rlv(
                &resolve_data_dir(data_dir),
                &dir,
                &name,
                &region,
                &country,
                transcode_h264,
            )?;
        }
        Commands::FromYoutube {
            url,
            gpx,
            name,
            region,
            country,
            data_dir,
        } => {
            cmd_from_youtube(
                &resolve_data_dir(data_dir),
                &url,
                &gpx,
                &name,
                &region,
                &country,
            )?;
        }
        Commands::Catalog { action } => match action {
            CatalogCommands::List { data_dir } => {
                cmd_catalog_list(&resolve_data_dir(data_dir)).await?;
            }
            CatalogCommands::Download { id, data_dir } => {
                cmd_catalog_download(&resolve_data_dir(data_dir), &id).await?;
            }
        },
        Commands::OptimizeVideo { route_id, data_dir } => {
            cmd_optimize_video(&resolve_data_dir(data_dir), &route_id).await?;
        }
        Commands::Serve {
            host,
            port,
            data_dir,
            simulator,
            static_dir,
            no_preload,
        } => {
            let config = ServerConfig {
                host,
                port,
                data_dir: resolve_data_dir(data_dir),
                simulator,
                static_dir,
                offline_seed: false,
                preload_videos: !no_preload,
            };
            run_server(config).await?;
        }
    }

    Ok(())
}
