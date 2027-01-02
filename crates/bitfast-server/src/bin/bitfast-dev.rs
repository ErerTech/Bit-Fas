//! `bitfast-dev` — headless Bit-Fast host.
//!
//! Lets you try the phone client without building the Tauri desktop app, and
//! doubles as a scriptable host for firewall and throughput checks.
//!
//! ```text
//! cargo run -p bitfast-server --bin bitfast-dev -- --share ~/Videos/clip.mp4
//! ```
//!
//! Commands (typed into the terminal):
//!   devices | approve <id> | deny <id> | revoke <id>
//!   uploads | accept <id> | decline <id> | cancel <id>
//!   share <path> | status | newcode | stop | quit

use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use bitfast_core::events::HostEvent;
use bitfast_core::session::DeviceView;
use bitfast_core::uploads::UploadView;
use bitfast_server::net::{is_private_ipv4, list_lan_addresses, DEFAULT_PORT};
use bitfast_server::paths;
use bitfast_server::{start_session, AppState, LanServer, ServerConfig, SessionInfo};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::Mutex;

struct Args {
    bind_ip: Option<IpAddr>,
    port: u16,
    host_name: String,
    incoming_dir: PathBuf,
    db_path: PathBuf,
    share: Vec<PathBuf>,
    auto_accept: bool,
    ephemeral: bool,
    /// Serve TLS 1.3 for the native mobile app instead of plain HTTP.
    native_tls: bool,
}

impl Default for Args {
    fn default() -> Self {
        Self {
            bind_ip: None,
            port: DEFAULT_PORT,
            host_name: "Bit-Fast host".to_string(),
            incoming_dir: paths::default_incoming_dir(),
            db_path: paths::default_db_path(),
            share: Vec::new(),
            auto_accept: false,
            ephemeral: false,
            native_tls: false,
        }
    }
}

fn parse_args() -> Result<Option<Args>, String> {
    let mut args = Args::default();
    let mut raw = std::env::args().skip(1);
    while let Some(arg) = raw.next() {
        match arg.as_str() {
            "--bind" => {
                let value = raw.next().ok_or("--bind needs an address")?;
                args.bind_ip = Some(value.parse().map_err(|_| format!("bad address: {value}"))?);
            }
            "--port" => {
                let value = raw.next().ok_or("--port needs a number")?;
                args.port = value.parse().map_err(|_| format!("bad port: {value}"))?;
            }
            "--host-name" => {
                args.host_name = raw.next().ok_or("--host-name needs a value")?;
            }
            "--incoming" => {
                args.incoming_dir = PathBuf::from(raw.next().ok_or("--incoming needs a path")?);
            }
            "--db" => {
                args.db_path = PathBuf::from(raw.next().ok_or("--db needs a path")?);
            }
            "--share" => {
                args.share
                    .push(PathBuf::from(raw.next().ok_or("--share needs a path")?));
            }
            "--auto-accept" => args.auto_accept = true,
            "--native" => args.native_tls = true,
            "--ephemeral" => args.ephemeral = true,
            "--help" | "-h" => {
                print_help();
                return Ok(None);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(Some(args))
}

fn print_help() {
    println!(
        "bitfast-dev — headless Bit-Fast host\n\n\
         USAGE:\n  \
         bitfast-dev [--bind IP] [--port PORT] [--host-name NAME]\n              \
         [--incoming DIR] [--db FILE] [--share FILE]... [--auto-accept] [--ephemeral]\n              \
         [--native]\n\n\
         OPTIONS:\n  \
         --bind IP        LAN address to listen on (default: auto-detect)\n  \
         --port PORT      TCP port (default: {DEFAULT_PORT}, 0 = any free port)\n  \
         --share FILE     Share a file with phones (repeatable)\n  \
         --incoming DIR   Where completed uploads are stored\n  \
         --db FILE        SQLite resume database\n  \
         --auto-accept    Accept uploads from approved devices automatically\n  \
         --ephemeral      Keep resume metadata in memory only\n  \
         --native         Serve TLS 1.3 with a pinned certificate (mobile app only)"
    );
}

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), String> {
    let Some(args) = parse_args()? else {
        return Ok(());
    };

    let bind_ip = match args.bind_ip {
        Some(ip) => ip,
        None => {
            let best = list_lan_addresses()
                .iter()
                .find(|address| address.is_private)
                .map(|address| address.ip)
                .unwrap_or(Ipv4Addr::LOCALHOST);
            if !is_private_ipv4(best) {
                eprintln!(
                    "warning: no private LAN address found; binding to {best}. \
                     A phone will not be able to connect."
                );
            }
            IpAddr::V4(best)
        }
    };

    let mut config = ServerConfig::new(bind_ip, args.incoming_dir.clone(), args.db_path.clone());
    config.port = args.port;
    config.host_name = args.host_name;
    config.auto_accept_uploads = args.auto_accept;
    config.ephemeral_db = args.ephemeral;
    if args.native_tls {
        config.transport = bitfast_server::server::TransportMode::Native;
    }

    println!(
        "Bit-Fast {} (protocol {})",
        env!("CARGO_PKG_VERSION"),
        bitfast_core::PROTOCOL_VERSION
    );
    println!("Incoming folder: {}", config.incoming_dir.display());

    let server = start_session(config).await.map_err(|err| err.to_string())?;
    let state = server.state().clone();
    for path in &args.share {
        match state.add_shared_file(path) {
            Ok(file) => println!(
                "sharing: {} ({} bytes, id {})",
                file.file.name,
                file.file.size_bytes,
                short(&file.file.id)
            ),
            Err(err) => eprintln!("could not share {}: {err}", path.display()),
        }
    }
    print_pairing(&server.info());
    spawn_event_printer(state.subscribe());

    let slot: Arc<Mutex<Option<LanServer>>> = Arc::new(Mutex::new(Some(server)));

    println!(
        "\nCommands: devices | approve <id> | deny <id> | revoke <id> | uploads | \
         accept <id> | decline <id> | cancel <id> | share <path> | status | newcode | stop | quit\n"
    );
    print_prompt();

    let stdin = BufReader::new(tokio::io::stdin());
    let mut lines = stdin.lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let mut parts = line.trim().splitn(2, ' ');
        let command = parts.next().unwrap_or("").to_ascii_lowercase();
        let argument = parts.next().unwrap_or("").trim().to_string();
        if command.is_empty() {
            print_prompt();
            continue;
        }

        // Clone the state so no lock is held while commands run.
        let state: AppState = {
            let guard = slot.lock().await;
            match guard.as_ref() {
                Some(server) => server.state().clone(),
                None => {
                    println!("The session is stopped. Start Bit-Fast again to share.");
                    break;
                }
            }
        };

        match command.as_str() {
            "devices" => {
                let snapshot = state.snapshot();
                if snapshot.devices.is_empty() {
                    println!("(no devices yet)");
                }
                for device in &snapshot.devices {
                    println!(
                        "  {}  {:<24} {:<8} state={} upload={} download={}",
                        short(&device.id),
                        device.name,
                        device.platform,
                        device.state.as_str(),
                        device.can_upload,
                        device.can_download
                    );
                }
            }
            "approve" => match find_device(&state, &argument) {
                Some(device) => match state.approve_device(&device.id, true, true) {
                    Ok(view) => println!("approved {} ({})", view.name, short(&view.id)),
                    Err(err) => println!("error: {err}"),
                },
                None => println!("no device matches '{argument}'"),
            },
            "deny" => match find_device(&state, &argument) {
                Some(device) => match state.deny_device(&device.id) {
                    Ok(view) => println!("denied {} ({})", view.name, short(&view.id)),
                    Err(err) => println!("error: {err}"),
                },
                None => println!("no device matches '{argument}'"),
            },
            "revoke" => match find_device(&state, &argument) {
                Some(device) => match state.revoke_device(&device.id) {
                    Ok(view) => println!("revoked {} ({})", view.name, short(&view.id)),
                    Err(err) => println!("error: {err}"),
                },
                None => println!("no device matches '{argument}'"),
            },
            "uploads" => {
                let snapshot = state.snapshot();
                if snapshot.uploads.is_empty() {
                    println!("(no uploads yet)");
                }
                for upload in &snapshot.uploads {
                    println!(
                        "  {}  {:<28} {:>10}/{:<10} {}  from {}",
                        short(&upload.id),
                        upload.name,
                        upload.received_bytes,
                        upload.size_bytes,
                        upload.status.as_str(),
                        upload.device_name
                    );
                }
            }
            "accept" => match find_upload(&state, &argument) {
                Some(upload) => match state.approve_upload(&upload.id) {
                    Ok(view) => println!("accepted {} ({})", view.name, short(&view.id)),
                    Err(err) => println!("error: {err}"),
                },
                None => println!("no upload matches '{argument}'"),
            },
            "decline" => match find_upload(&state, &argument) {
                Some(upload) => match state.decline_upload(&upload.id).await {
                    Ok(view) => println!("declined {} ({})", view.name, short(&view.id)),
                    Err(err) => println!("error: {err}"),
                },
                None => println!("no upload matches '{argument}'"),
            },
            "cancel" => match find_upload(&state, &argument) {
                Some(upload) => match state.cancel_upload(&upload.id).await {
                    Ok(view) => println!("cancelled {} ({})", view.name, short(&view.id)),
                    Err(err) => println!("error: {err}"),
                },
                None => println!("no upload matches '{argument}'"),
            },
            "share" => {
                if argument.is_empty() {
                    println!("usage: share <path>");
                } else {
                    match state.add_shared_file(std::path::Path::new(&argument)) {
                        Ok(file) => println!(
                            "sharing: {} ({} bytes, id {})",
                            file.file.name,
                            file.file.size_bytes,
                            short(&file.file.id)
                        ),
                        Err(err) => println!("error: {err}"),
                    }
                }
            }
            "status" => {
                let snapshot = state.snapshot();
                println!(
                    "running={} host={} devices={} pending={} shared={} uploads={} staged_bytes={}",
                    snapshot.running,
                    snapshot.host_name,
                    snapshot.devices.len(),
                    snapshot.pending_devices.len(),
                    snapshot.shared_files.len(),
                    snapshot.uploads.len(),
                    snapshot.staged_bytes
                );
            }
            "newcode" => {
                let guard = slot.lock().await;
                if let Some(server) = guard.as_ref() {
                    match server.refresh_pairing_code() {
                        Ok(info) => print_pairing(&info),
                        Err(err) => println!("error: {err}"),
                    }
                }
            }
            "stop" => {
                let taken = slot.lock().await.take();
                if let Some(server) = taken {
                    server.stop().await;
                }
                println!(
                    "session stopped; every device token is now invalid. Press Ctrl-C to exit."
                );
            }
            "quit" | "exit" => {
                let taken = slot.lock().await.take();
                if let Some(server) = taken {
                    server.stop().await;
                }
                break;
            }
            other => println!("unknown command: {other}"),
        }
        print_prompt();
    }

    let taken = slot.lock().await.take();
    if let Some(server) = taken {
        server.stop().await;
    }
    Ok(())
}

fn spawn_event_printer(mut events: tokio::sync::broadcast::Receiver<HostEvent>) {
    tokio::spawn(async move {
        loop {
            match events.recv().await {
                Ok(HostEvent::DeviceRequested { name, platform, .. }) => {
                    println!("\n>> {name} ({platform}) wants to connect. Run: devices, then approve <id>");
                }
                Ok(HostEvent::UploadRequested {
                    name,
                    size_bytes,
                    device_name,
                    ..
                }) => {
                    println!(
                        "\n>> {device_name} wants to send {name} ({size_bytes} bytes). \
                         Run: uploads, then accept <id>"
                    );
                }
                Ok(HostEvent::UploadCompleted {
                    name,
                    final_name,
                    size_bytes,
                    checksum,
                    ..
                }) => {
                    println!(
                        "\n>> received {name} as {final_name} ({size_bytes} bytes)\n   BLAKE3 {checksum}"
                    );
                }
                Ok(HostEvent::UploadFailed { name, error, .. }) => {
                    println!("\n>> upload of {name} failed: {error}");
                }
                Ok(HostEvent::SessionStopped { .. }) => {
                    println!("\n>> session stopped");
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                    println!("\n(event printer fell behind by {skipped} events)");
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

fn print_pairing(info: &SessionInfo) {
    println!("\n{}", info.qr_terminal);
    if info.encrypted {
        println!("Scan with the Bit-Fast app: {}", info.pairing_link);
        println!(
            "Address:                    {} (TLS 1.3)",
            info.manual_address
        );
        if let Some(fingerprint) = &info.certificate_fingerprint {
            println!("Pinned certificate:         {fingerprint}");
        }
    } else {
        println!("Open on your phone: {}", info.url);
    }
    println!("Pairing code:       {}", group_code(&info.pairing_code));
    let remaining = info
        .pairing_expires_at_ms
        .saturating_sub(bitfast_core::tokens::now_ms())
        / 1000;
    println!("Code expires in {remaining}s (the QR code already contains it).");
    if info.encrypted {
        println!(
            "Encrypted session: the mobile app pins the certificate above. Browsers \
             cannot verify it, so this session is for the app only.\n"
        );
    } else {
        println!("Plain HTTP on your LAN: not encrypted. Use a network you trust.\n");
    }
}

fn group_code(code: &str) -> String {
    code.chars()
        .collect::<Vec<_>>()
        .chunks(4)
        .map(|chunk| chunk.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join("-")
}

fn short(id: &str) -> String {
    id.chars().take(12).collect()
}

fn find_device(state: &AppState, needle: &str) -> Option<DeviceView> {
    let needle = needle.trim();
    if needle.is_empty() {
        return None;
    }
    state
        .snapshot()
        .devices
        .into_iter()
        .find(|device| device.id.starts_with(needle) || device.name.eq_ignore_ascii_case(needle))
}

fn find_upload(state: &AppState, needle: &str) -> Option<UploadView> {
    let needle = needle.trim();
    if needle.is_empty() {
        return None;
    }
    state
        .snapshot()
        .uploads
        .into_iter()
        .find(|upload| upload.id.starts_with(needle) || upload.name.eq_ignore_ascii_case(needle))
}

fn print_prompt() {
    use std::io::Write;
    print!("bitfast> ");
    let _ = std::io::stdout().flush();
}
