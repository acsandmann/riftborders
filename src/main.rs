mod border;
mod commands;
mod config;
mod daemon;
mod skylight;

use std::path::{Path, PathBuf};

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
            "--help" | "-h" => {
                println!(
                    "riftborders [stop|reload|status|enable|disable|config|doctor] [--config PATH] [--janky] [key=value ...]\nConfig: ~/.config/riftborders/config.toml. Run 'riftborders reload' after editing."
                );
                return Ok(());
            }
            "--version" | "-v" | "-V" => {
                println!("riftborders {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--janky" => legacy = true,
            "--config" => path = Some(PathBuf::from(args.next().ok_or("--config needs a path")?)),
            "stop" | "reload" | "status" | "enable" | "disable" | "config" | "doctor"
                if operation.is_none() =>
            {
                operation = Some(arg)
            }
            _ if arg.contains('=') => options.push(arg),
            _ => return Err(format!("unknown argument: {arg}").into()),
        }
    }
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("HOME is not set")?);
    let directory = commands::directory(&home)?;
    let socket = directory.join("commands");
    if let Some(op) = operation {
        if path.is_some() || !options.is_empty() {
            return Err("commands do not accept startup options".into());
        }
        if let Some(reply) = commands::send(&socket, &op, false)? {
            if !reply.is_empty() {
                println!("{reply}");
            }
        } else if op == "config" {
            println!(
                "{:#?}",
                Config::read(&Config::path(&home, None)?, false, &[], legacy)?
            );
        } else if op == "status" || op == "doctor" {
            println!("stopped");
        } else {
            return Err("RiftBorders is not running".into());
        }
        return Ok(());
    }
    let Some(_lock) = commands::instance_lock(&directory)? else {
        if path.is_some() || options.is_empty() {
            return Err("RiftBorders is already running".into());
        }
        let reply = commands::send(&socket, &options.join("\0"), true)?
            .ok_or("daemon command socket unavailable")?;
        if !reply.is_empty() {
            println!("{reply}");
        }
        return Ok(());
    };
    daemon::run(&home, path.as_deref(), &options, socket, legacy)
}

fn main() {
    if let Err(error) = objc2::rc::autoreleasepool(|_| run()) {
        eprintln!("riftborders: {error}");
        std::process::exit(1);
    }
}
