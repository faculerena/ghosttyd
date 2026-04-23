use std::os::unix::io::{AsRawFd, OwnedFd};
use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket};
use futures_util::{SinkExt, StreamExt};
use nix::libc;
use nix::pty::openpty;
use nix::unistd::{execve, fork, ForkResult, Pid};
use std::ffi::CString;
use tokio::io::unix::AsyncFd;
use tracing::{debug, info, warn};

use crate::apc::ApcInterceptor;
use crate::ws_protocol::{
    decode_client_msg, encode_image_delete, encode_image_frame, encode_term_data, ClientMsg,
};

pub struct SessionConfig {
    /// Executable to run (full path or name resolvable via PATH).
    pub command: String,
    /// Arguments passed to the command (not including argv[0]).
    pub command_args: Vec<String>,
    pub initial_cols: u16,
    pub initial_rows: u16,
}

pub async fn handle(socket: WebSocket, config: Arc<SessionConfig>) {
    if let Err(e) = run_session(socket, config).await {
        warn!("session error: {e}");
    }
}

async fn run_session(socket: WebSocket, config: Arc<SessionConfig>) -> anyhow::Result<()> {
    // Resolve before fork so execve gets a full path
    let exe_path = resolve_command(&config.command);

    let pty = openpty(None, None)?;
    let master = OwnedFd::from(pty.master);
    let slave = OwnedFd::from(pty.slave);

    set_winsize(slave.as_raw_fd(), config.initial_cols, config.initial_rows);

    let child_pid: Pid = match unsafe { fork()? } {
        ForkResult::Child => {
            drop(master);
            let slave_fd = slave.as_raw_fd();
            unsafe {
                libc::setsid();
                libc::ioctl(slave_fd, libc::TIOCSCTTY as _, 0i32);
                libc::dup2(slave_fd, libc::STDIN_FILENO);
                libc::dup2(slave_fd, libc::STDOUT_FILENO);
                libc::dup2(slave_fd, libc::STDERR_FILENO);
                if slave_fd > 2 {
                    libc::close(slave_fd);
                }
            }
            let exe = CString::new(exe_path.as_str())?;
            let mut args: Vec<CString> = Vec::with_capacity(1 + config.command_args.len());
            args.push(exe.clone());
            for a in &config.command_args {
                args.push(CString::new(a.as_str())?);
            }
            let env = build_env();
            let _ = execve(&exe, &args, &env);
            std::process::exit(1);
        }
        ForkResult::Parent { child } => {
            drop(slave);
            child
        }
    };

    info!("spawned '{}' pid={child_pid}", config.command);

    unsafe {
        let flags = libc::fcntl(master.as_raw_fd(), libc::F_GETFL);
        libc::fcntl(master.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK);
    }

    // Wrap in Arc so we can share the raw fd without holding a borrow across awaits
    let pty_fd = master.as_raw_fd();
    let async_master = AsyncFd::new(master)?;
    let (mut ws_send, mut ws_recv) = socket.split();
    let mut interceptor = ApcInterceptor::new();
    let mut read_buf = vec![0u8; 65536];

    loop {
        tokio::select! {
            result = async_master.readable() => {
                let mut guard = result?;

                // Collect all pending output without awaiting
                let mut outbound: Vec<Vec<u8>> = Vec::new();
                let mut pty_acks: Vec<Vec<u8>> = Vec::new();
                let mut eof = false;

                loop {
                    match guard.try_io(|inner| {
                        let n = unsafe {
                            libc::read(
                                inner.as_raw_fd(),
                                read_buf.as_mut_ptr() as *mut libc::c_void,
                                read_buf.len(),
                            )
                        };
                        if n < 0 {
                            Err(std::io::Error::last_os_error())
                        } else {
                            Ok(n as usize)
                        }
                    }) {
                        Ok(Ok(0)) => { eof = true; break; }
                        Ok(Ok(n)) => {
                            let (term_data, images) = interceptor.feed(&read_buf[..n]);
                            if !term_data.is_empty() {
                                outbound.push(encode_term_data(&term_data));
                            }
                            for img in images {
                                if img.is_delete {
                                    outbound.push(encode_image_delete(img.id));
                                } else {
                                    outbound.push(encode_image_frame(
                                        img.id, img.format,
                                        img.pixel_w, img.pixel_h,
                                        img.cell_cols, img.cell_rows,
                                        &img.pixels,
                                    ));
                                    if img.needs_ack {
                                        pty_acks.push(
                                            format!("\x1b_Gi={};OK\x1b\\", img.id)
                                                .into_bytes(),
                                        );
                                    }
                                }
                            }
                        }
                        Ok(Err(e)) => {
                            // EIO means the PTY slave was closed (child exited) — treat as EOF
                            if e.raw_os_error() == Some(libc::EIO) {
                                eof = true;
                            }
                            break;
                        }
                        Err(_) => break, // WouldBlock
                    }
                }

                // Drop the guard before any await points
                drop(guard);

                // Send PTY ACKs synchronously (no await needed)
                for ack in &pty_acks {
                    write_to_pty(pty_fd, ack);
                }

                // Forward collected messages to browser
                for msg in outbound {
                    ws_send.send(Message::Binary(msg.into())).await?;
                }

                if eof {
                    debug!("PTY EOF");
                    break;
                }
            }

            msg = ws_recv.next() => {
                match msg {
                    None => break,
                    Some(Ok(Message::Binary(data))) => {
                        match decode_client_msg(&data) {
                            ClientMsg::Input(bytes) => write_to_pty(pty_fd, &bytes),
                            ClientMsg::Resize { cols, rows } => {
                                set_winsize(pty_fd, cols, rows);
                            }
                            ClientMsg::Unknown => {}
                        }
                    }
                    Some(Ok(Message::Close(_))) => break,
                    Some(Err(e)) => {
                        warn!("ws error: {e}");
                        break;
                    }
                    _ => {}
                }
            }
        }
    }

    let _ = nix::sys::wait::waitpid(
        child_pid,
        Some(nix::sys::wait::WaitPidFlag::WNOHANG),
    );
    info!("session ended pid={child_pid}");
    Ok(())
}

/// Resolve a command name to its full path by searching PATH,
/// mirroring what a shell does when you type a bare command name.
pub fn resolve_command(cmd: &str) -> String {
    // Already absolute or relative — use as-is
    if cmd.starts_with('/') || cmd.starts_with('.') {
        return cmd.to_string();
    }
    let path_var = std::env::var("PATH").unwrap_or_else(|_| "/usr/local/bin:/usr/bin:/bin".into());
    for dir in path_var.split(':') {
        let candidate = format!("{dir}/{cmd}");
        if std::fs::metadata(&candidate).map(|m| m.is_file()).unwrap_or(false) {
            return candidate;
        }
    }
    cmd.to_string() // fall back to bare name; execve will fail with a clear error
}

fn build_env() -> Vec<CString> {
    let mut env: Vec<CString> = vec![
        CString::new("TERM=xterm-256color").unwrap(),
        CString::new("COLORTERM=truecolor").unwrap(),
        CString::new("TERM_PROGRAM=ghostty").unwrap(),
    ];
    for key in ["HOME", "USER", "PATH", "LANG", "SHELL", "XDG_RUNTIME_DIR"] {
        if let Ok(val) = std::env::var(key) {
            if let Ok(s) = CString::new(format!("{key}={val}")) {
                env.push(s);
            }
        }
    }
    env
}

fn set_winsize(fd: std::os::raw::c_int, cols: u16, rows: u16) {
    let ws = libc::winsize {
        ws_col: cols,
        ws_row: rows,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    unsafe {
        libc::ioctl(fd, libc::TIOCSWINSZ as _, &ws as *const _);
    }
}

fn write_to_pty(fd: std::os::raw::c_int, data: &[u8]) {
    let mut off = 0;
    while off < data.len() {
        let n = unsafe {
            libc::write(
                fd,
                data[off..].as_ptr() as *const libc::c_void,
                data.len() - off,
            )
        };
        if n <= 0 {
            break;
        }
        off += n as usize;
    }
}
