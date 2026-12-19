//! Authentication helper CLI for external services used by patto embeds
//! (e.g. Synology Photos with 2FA `device_id` registration).

use std::io::{self, BufRead, IsTerminal, Write};
use std::process::Command;

use clap::{Parser, Subcommand};
use patto::synology_photos::{
    client::{
        credentials_path, fetch_thumbnail_bytes_blocking, load_credentials_file, login_blocking,
        remove_credential_for_host, save_credential, SynologyCredential, DEFAULT_DEVICE_NAME,
    },
    normalize_host_key,
};

#[derive(Parser)]
#[command(
    name = "patto-auth",
    version,
    about = "Manage credentials for patto embeds"
)]
struct Cli {
    #[command(subcommand)]
    command: ServiceCommand,
}

#[derive(Subcommand)]
enum ServiceCommand {
    /// Manage Synology Photos credentials (~/.config/patto/credentials.toml)
    Synology {
        #[command(subcommand)]
        action: SynologyAction,
    },
}

#[derive(Subcommand)]
enum SynologyAction {
    /// Log in to Synology Photos (supports 2FA device_id registration) and save credentials
    Login {
        /// Base URL of your Synology Photos instance (e.g. https://photos.example.com)
        #[arg(long)]
        url: Option<String>,
        /// Additional host aliases for the same NAS (e.g. Tailscale / LAN IP / QuickConnect)
        #[arg(long = "host")]
        extra_hosts: Vec<String>,
        /// DSM account username
        #[arg(long)]
        account: Option<String>,
        /// Read password from stdin instead of interactive prompt
        #[arg(long)]
        password_stdin: bool,
        /// 6-digit 2FA OTP code (prompted automatically if required by DSM)
        #[arg(long)]
        otp: Option<String>,
        /// Trusted device name registered in DSM (default: patto)
        #[arg(long, default_value = DEFAULT_DEVICE_NAME)]
        device_name: String,
    },
    /// Show configured Synology Photos accounts and optionally verify login
    Status {
        /// Actually test logging in to each configured NAS
        #[arg(long)]
        check: bool,
    },
    /// Remove saved Synology Photos credentials for a host
    Logout {
        /// Hostname (e.g. photos.example.com) to remove
        #[arg(long)]
        host: String,
    },
    /// Download a Synology Photos thumbnail (public or private) to a file (used by Neovim)
    Thumb {
        /// Synology Photos URL
        url: String,
        /// Output file path
        #[arg(short, long)]
        output: std::path::PathBuf,
    },
}

fn prompt_line(label: &str) -> anyhow::Result<String> {
    print!("{label}");
    io::stdout().flush()?;
    let mut buf = String::new();
    io::stdin().lock().read_line(&mut buf)?;
    Ok(buf.trim().to_string())
}

fn prompt_password(label: &str) -> anyhow::Result<String> {
    if !io::stdin().is_terminal() {
        let mut buf = String::new();
        io::stdin().lock().read_line(&mut buf)?;
        return Ok(buf.trim_end_matches(&['\r', '\n'][..]).to_string());
    }
    print!("{label}");
    io::stdout().flush()?;
    #[cfg(unix)]
    let _ = Command::new("stty").arg("-echo").status();
    let mut buf = String::new();
    let res = io::stdin().lock().read_line(&mut buf);
    #[cfg(unix)]
    let _ = Command::new("stty").arg("echo").status();
    println!();
    res?;
    Ok(buf.trim_end_matches(&['\r', '\n'][..]).to_string())
}

fn normalize_base_url(input: &str) -> anyhow::Result<String> {
    let trimmed = input.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        anyhow::bail!("URL cannot be empty");
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    };
    let parsed = url::Url::parse(&with_scheme)?;
    let host = parsed
        .host_str()
        .ok_or_else(|| anyhow::anyhow!("Invalid URL: missing host"))?;
    let origin = match parsed.port() {
        Some(port) => format!("{}://{}:{}", parsed.scheme(), host, port),
        None => format!("{}://{}", parsed.scheme(), host),
    };
    let path = parsed.path().trim_end_matches('/');
    if path == "/photo" || path.starts_with("/photo/") {
        Ok(format!("{origin}/photo"))
    } else {
        Ok(origin)
    }
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.command {
        ServiceCommand::Synology { action } => match action {
            SynologyAction::Login {
                url,
                extra_hosts,
                account,
                password_stdin,
                otp,
                device_name,
            } => {
                let raw_url = match url {
                    Some(u) => u,
                    None => prompt_line("Synology Photos URL (e.g. https://photos.example.com): ")?,
                };
                let api_base = normalize_base_url(&raw_url)?;
                let primary_host = normalize_host_key(&api_base)
                    .ok_or_else(|| anyhow::anyhow!("Invalid host in URL: {api_base}"))?;

                let mut hosts = vec![primary_host];
                for h in extra_hosts {
                    if let Some(norm) = normalize_host_key(&h) {
                        hosts.push(norm);
                    }
                }
                if hosts.len() == 1 && io::stdin().is_terminal() {
                    let more = prompt_line(
                        "Additional host aliases (comma or space separated, e.g. Tailscale/LAN, optional): ",
                    )?;
                    for h in more.split(|c: char| c == ',' || c.is_whitespace()) {
                        if let Some(norm) = normalize_host_key(h) {
                            hosts.push(norm);
                        }
                    }
                }

                let account = match account {
                    Some(a) => a,
                    None => prompt_line("DSM Account: ")?,
                };
                let password = if password_stdin {
                    let mut buf = String::new();
                    io::stdin().lock().read_line(&mut buf)?;
                    buf.trim_end_matches(&['\r', '\n'][..]).to_string()
                } else {
                    prompt_password("DSM Password: ")?
                };

                let mut otp_code = otp;
                let session = match login_blocking(
                    &api_base,
                    &account,
                    &password,
                    otp_code.as_deref(),
                    None,
                    Some(&device_name),
                ) {
                    Ok(s) => s,
                    Err(e) if (e.contains("403") || e.contains("406")) && otp_code.is_none() => {
                        let entered = prompt_line("2FA OTP code (6 digits): ")?;
                        otp_code = Some(entered);
                        login_blocking(
                            &api_base,
                            &account,
                            &password,
                            otp_code.as_deref(),
                            None,
                            Some(&device_name),
                        )
                        .map_err(|err| anyhow::anyhow!("Login failed: {err}"))?
                    }
                    Err(e) => anyhow::bail!("Login failed: {e}"),
                };

                let has_did = session.device_id.is_some();
                let saved_path = save_credential(SynologyCredential {
                    hosts: hosts.clone(),
                    account,
                    password,
                    device_id: session.device_id,
                    device_name: Some(device_name),
                })?;

                println!("Saved credentials to {}", saved_path.display());
                println!("Hosts: {}", hosts.join(", "));
                if has_did {
                    println!(
                        "2FA trusted device_id registered (future logins will not prompt for OTP)."
                    );
                }
            }
            SynologyAction::Status { check } => {
                let path = credentials_path()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "(unknown)".to_string());
                let file = load_credentials_file();
                if file.synology_photos.is_empty() {
                    println!("No Synology Photos credentials saved in {path}.");
                    return Ok(());
                }
                println!("Credentials file: {path}");
                for cred in &file.synology_photos {
                    let did_state = if cred.device_id.is_some() {
                        "device_id saved"
                    } else {
                        "no device_id"
                    };
                    println!(
                        "- hosts=[{}] account={} ({})",
                        cred.hosts.join(", "),
                        cred.account,
                        did_state
                    );
                    if check {
                        if let Some(first_host) = cred.hosts.first() {
                            let api_base = format!("https://{first_host}");
                            match login_blocking(
                                &api_base,
                                &cred.account,
                                &cred.password,
                                None,
                                cred.device_id.as_deref(),
                                cred.device_name.as_deref(),
                            ) {
                                Ok(_) => println!("  -> login OK ({api_base})"),
                                Err(e) => println!("  -> login FAILED ({api_base}): {e}"),
                            }
                        }
                    }
                }
            }
            SynologyAction::Logout { host } => {
                if remove_credential_for_host(&host)? {
                    println!("Removed credentials matching {host}.");
                } else {
                    println!("No credentials matched {host}.");
                }
            }
            SynologyAction::Thumb { url, output } => {
                let bytes = fetch_thumbnail_bytes_blocking(&url).map_err(|e| anyhow::anyhow!(e))?;
                let mime = detect_image_mime(&bytes);
                std::fs::write(&output, &bytes)?;
                println!("{mime}");
            }
        },
    }
    Ok(())
}

fn detect_image_mime(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if bytes.starts_with(b"GIF8") {
        "image/gif"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else {
        "image/jpeg"
    }
}
