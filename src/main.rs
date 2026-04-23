mod apc;
mod ghostty_ffi;
mod server;
mod session;
mod ws_protocol;

use std::net::SocketAddr;
use std::sync::Arc;

use clap::Parser;
use tracing::info;
use tracing_subscriber::EnvFilter;

use server::AppState;
use session::SessionConfig;

#[derive(Parser)]
#[command(
    name = "ghosttyd",
    about = "Web terminal with kitty image protocol support",
    // Allow trailing args: ghosttyd [options] -- <command> [args...]
    // or simply:           ghosttyd [options] <command> [args...]
    trailing_var_arg = true,
)]
struct Args {
    /// Port to listen on
    #[arg(short, long, default_value_t = 7681)]
    port: u16,

    /// Frontend dist directory (optional; uses bundled HTML if not set)
    #[arg(long)]
    dist: Option<String>,

    /// Command to run in the terminal, plus its arguments.
    /// Defaults to $SHELL or /bin/bash if omitted.
    #[arg(value_name = "COMMAND", num_args = 0..)]
    command: Vec<String>,
}

/// Query the parent terminal's cell pixel size via TIOCGWINSZ.
/// Returns (cell_px_w, cell_px_h), or (0, 0) if not available.
fn parent_cell_px() -> (u16, u16) {
    let mut ws: nix::libc::winsize = unsafe { std::mem::zeroed() };
    let ret = unsafe { nix::libc::ioctl(0, nix::libc::TIOCGWINSZ as _, &mut ws as *mut _) };
    if ret == 0 && ws.ws_xpixel > 0 && ws.ws_col > 0 && ws.ws_ypixel > 0 && ws.ws_row > 0 {
        (ws.ws_xpixel / ws.ws_col, ws.ws_ypixel / ws.ws_row)
    } else {
        (0, 0)
    }
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::from_default_env()
                .add_directive("ghosttyd=info".parse().unwrap()),
        )
        .init();

    let args = Args::parse();

    let (command, command_args) = if args.command.is_empty() {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".into());
        (shell, vec![])
    } else {
        let mut it = args.command.into_iter();
        let cmd = it.next().unwrap();
        (cmd, it.collect())
    };

    let config = Arc::new(SessionConfig {
        command,
        command_args,
        initial_cols: 80,
        initial_rows: 24,
    });

    let state = AppState {
        config,
        dist_dir: args.dist,
        parent_cell_px: parent_cell_px(),
    };

    let app = server::router(state);
    let addr = SocketAddr::from(([0, 0, 0, 0], args.port));
    info!("listening on http://{addr}");

    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    axum::serve(listener, app).await.unwrap();
}
