//! `fnote` — FolderNote CLI companion.
//!
//! Examples:
//!   fnote set ~/Projects/acme "Client site, due March" --tag client --status Active
//!   fnote get ~/Projects/acme
//!   fnote search "tag:client status:active"
//!   fnote list --tag client
//!   fnote export --format json
//!   fnote draft-assist ~/Projects/acme

use clap::{Parser, Subcommand};
use fn_ipc::{read_frame, write_frame, Request, Response};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "fnote", version, about = "FolderNote command-line companion")]
struct Cli {
    /// Path to agent Unix socket (macOS/Linux).
    #[arg(long, default_value = "/tmp/foldernote.sock")]
    socket: String,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Create or update a folder note.
    Set {
        path: PathBuf,
        summary: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long, default_value = "")]
        body: String,
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        color: Option<String>,
        #[arg(long = "tag")]
        tags: Vec<String>,
        #[arg(long)]
        pinned: bool,
        #[arg(long)]
        private: bool,
    },
    /// Show the note attached to a folder.
    Get { path: PathBuf },
    /// Full-text search across notes (`tag:`, `status:`, `path:`).
    Search {
        query: String,
        #[arg(long, default_value_t = 25)]
        limit: usize,
    },
    /// List annotated folders.
    List {
        #[arg(long)]
        tag: Option<String>,
        #[arg(long)]
        status: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Delete a folder note.
    Delete { path: PathBuf },
    /// Compute live stats for a folder.
    Stats { path: PathBuf },
    /// Export notes (`json`, `csv`, `md`, `html`).
    Export {
        #[arg(long, default_value = "json")]
        format: String,
    },
    /// Draft a one-line summary using local filenames/extensions only.
    DraftAssist { path: PathBuf },
    /// List orphaned folders whose paths no longer exist.
    Orphans,
    /// Activate an offline Ed25519 license key (from the one-time 2,000-key batch).
    Activate { key: String },
    /// Check current offline license activation status.
    LicenseStatus,
}

#[cfg(unix)]
fn send_request(socket_path: &str, req: &Request) -> Result<Response, Box<dyn std::error::Error>> {
    use std::os::unix::net::UnixStream;
    let mut stream = UnixStream::connect(socket_path)?;
    write_frame(&mut stream, req)?;
    Ok(read_frame(&mut stream)?)
}

#[cfg(windows)]
fn send_request(socket_path: &str, req: &Request) -> Result<Response, Box<dyn std::error::Error>> {
    Ok(fn_ipc::send_request(socket_path, req, std::time::Duration::from_secs(5))?)
}

fn main() {
    let cli = Cli::parse();
    let req = match cli.command {
        Commands::Set {
            path,
            summary,
            title,
            body,
            status,
            color,
            tags,
            pinned,
            private,
        } => {
            let abs = std::fs::canonicalize(&path).unwrap_or(path);
            let derived_title = title.unwrap_or_else(|| {
                abs.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| abs.to_string_lossy().into_owned())
            });
            Request::SaveNote {
                path: abs.to_string_lossy().into_owned(),
                volume_uuid: String::new(),
                title: derived_title,
                summary,
                body_md: body,
                status,
                color,
                tags,
                pinned,
                private,
                review_at: None,
            }
        }
        Commands::Get { path } => {
            let abs = std::fs::canonicalize(&path).unwrap_or(path);
            Request::GetNote {
                path: abs.to_string_lossy().into_owned(),
                include_private_unlocked: false,
            }
        }
        Commands::Search { query, limit } => Request::Search { query, limit },
        Commands::List { tag, status, limit } => Request::ListNotes { tag, status, limit },
        Commands::Delete { path } => {
            let abs = std::fs::canonicalize(&path).unwrap_or(path);
            Request::DeleteNote {
                path: abs.to_string_lossy().into_owned(),
            }
        }
        Commands::Stats { path } => {
            let abs = std::fs::canonicalize(&path).unwrap_or(path);
            Request::ComputeStats {
                path: abs.to_string_lossy().into_owned(),
            }
        }
        Commands::Export { format } => Request::ExportAll {
            format,
            include_private: false,
        },
        Commands::DraftAssist { path } => {
            let abs = std::fs::canonicalize(&path).unwrap_or(path);
            Request::DraftAssist {
                path: abs.to_string_lossy().into_owned(),
            }
        }
        Commands::Orphans => Request::ListOrphans,
        Commands::Activate { key } => Request::ActivateLicense { key },
        Commands::LicenseStatus => Request::LicenseStatus,
    };

    match send_request(&cli.socket, &req) {
        Ok(resp) => println!("{}", serde_json::to_string_pretty(&resp).unwrap()),
        Err(e) => {
            eprintln!("fnote error: {e}");
            std::process::exit(1);
        }
    }
}
