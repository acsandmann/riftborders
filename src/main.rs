mod border;
mod commands;
mod config;
mod daemon;
mod skylight;

use std::path::{Path, PathBuf};
use std::time::Duration;

use commands::Request;
use config::Config;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn run() -> Result<()> {
    let mut args = std::env::args();
    let mut legacy = args
        .next()
        .is_some_and(|arg| Path::new(&arg).file_name().is_some_and(|n| n == "borders"));
    let mut path = None;
    let mut options = Vec::new();
    let mut operation = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" | "help" => {
                println!(
                    "riftborders [stop|reload|status|enable|disable|config|doctor] [--config PATH] [--janky] [key=value ...]\nConfig: ~/.config/riftborders/config.toml. Run 'riftborders reload' after editing."
                );
                return Ok(());
            }
            "--version" | "-v" | "-V" | "version" => {
                println!("riftborders {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--janky" => legacy = true,
            "--config" => path = Some(PathBuf::from(args.next().ok_or("--config needs a path")?)),
            _ if arg.contains('=') => options.push(arg),
            _ => {
                let command = Request::named(&arg)
                    .filter(|_| operation.is_none())
                    .ok_or_else(|| format!("unknown argument: {arg}"))?;
                operation = Some((command, arg));
            }
        }
    }
    if operation.is_some() && (path.is_some() || !options.is_empty()) {
        return Err("commands do not accept startup options".into());
    }
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("HOME is not set")?);
    let directory = commands::directory(&home)?;
    let socket = directory.join("commands");
    let reply = if let Some((command, text)) = operation {
        match commands::send(&socket, &text, Duration::ZERO)? {
            Some(reply) => reply,
            None if matches!(command, Request::Status) => "stopped".into(),
            None if matches!(command, Request::Config) => {
                let path = Config::path(&home, None)?;
                format!("{:#?}", Config::read(&path, false, &[], legacy)?)
            }
            None => return Err("RiftBorders is not running".into()),
        }
    } else {
        if let Some(_lock) = commands::instance_lock(&directory)? {
            let explicit = path.is_some();
            let path = Config::path(&home, path.as_deref())?;
            return daemon::run(
                daemon::ConfigSource {
                    path,
                    explicit,
                    options,
                    legacy,
                },
                socket,
            );
        }
        if path.is_some() || options.is_empty() {
            return Err("RiftBorders is already running".into());
        }
        commands::send(&socket, &options.join("\0"), Duration::from_millis(300))?
            .ok_or("daemon command socket unavailable")?
    };
    if !reply.is_empty() {
        println!("{reply}");
    }
    Ok(())
}

fn main() {
    if let Err(error) = objc2::rc::autoreleasepool(|_| run()) {
        eprintln!("riftborders: {error}");
        std::process::exit(1);
    }
}
