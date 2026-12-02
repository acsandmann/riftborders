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
    let reply = if let Some(op) = operation {
        if path.is_some() || !options.is_empty() {
            return Err("commands do not accept startup options".into());
        }
        match commands::send(&socket, &op, false)? {
            Some(reply) => reply,
            None if op == "config" => format!(
                "{:#?}",
                Config::read(&Config::path(&home, None)?, false, &[], legacy)?
            ),
            None if op == "status" || op == "doctor" => "stopped".into(),
            None => return Err("RiftBorders is not running".into()),
        }
    } else if let Some(_lock) = commands::instance_lock(&directory)? {
        return daemon::run(&home, path.as_deref(), &options, socket, legacy);
    } else {
        if path.is_some() || options.is_empty() {
            return Err("RiftBorders is already running".into());
        }
        commands::send(&socket, &options.join("\0"), true)?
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
