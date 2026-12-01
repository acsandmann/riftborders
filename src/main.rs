mod border;
mod commands;
mod config;
mod daemon;
mod signals;
mod skylight;

use config::Config;
use std::path::PathBuf;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn run() -> Result<()> {
    let mut path = None;
    let mut install = false;
    let mut legacy = std::env::args_os().next().is_some_and(|arg| {
        std::path::Path::new(&arg)
            .file_name()
            .is_some_and(|name| name == "borders")
    });
    let mut options = Vec::new();
    let mut operation = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                println!(
                    "riftborders [stop|reload|status|enable|disable|config|doctor] [--config PATH] [--janky] [key=value ...]\n                    Options: style, width, active_color, inactive_color, background_color,\n                    hidpi, ax_focus, blacklist, whitelist, order, apply-to.\n                    Config: ~/.config/riftborders/config.toml or ~/.config/borders/bordersrc"
                );
                return Ok(());
            }
            "--version" | "-V" | "-v" => {
                println!("riftborders {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--install-launch-agent" => install = true,
            "--janky" => legacy = true,
            "--config" => path = Some(PathBuf::from(args.next().ok_or("--config needs a path")?)),
            "start" | "stop" | "reload" | "status" | "enable" | "disable" | "config" | "doctor"
                if operation.is_none() =>
            {
                operation = Some(arg)
            }
            _ if arg.contains('=') => options.push(arg),
            _ => return Err(format!("unknown argument: {arg}").into()),
        }
    }
    if install {
        return install_launch_agent();
    }
    let operation = operation.as_deref();
    if matches!(operation, Some(op) if op != "config" && op != "doctor")
        && (path.is_some() || !options.is_empty())
    {
        return Err("this command takes no additional arguments".into());
    }
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("HOME is not set")?);
    let directory = commands::directory(&home)?;
    let socket = directory.join("commands");
    let print_reply = |reply: String| {
        if !reply.is_empty() {
            println!("{reply}");
        }
    };
    let diagnostic = matches!(operation, Some("status" | "config" | "doctor" | "start"));
    if let Some(op) = operation {
        let message = if op == "start" { "status" } else { op };
        if let Some(reply) = commands::send(&socket, message, !diagnostic)? {
            if path.is_some() || !options.is_empty() {
                return Err("query the running daemon without startup options".into());
            }
            print_reply(reply);
            return Ok(());
        }
    }

    match operation {
        Some("config") => {
            println!(
                "{:#?}",
                Config::load(&home, path.as_deref(), &options, legacy)?
            );
            return Ok(());
        }
        Some("doctor") => {
            println!(
                "stopped, desktop Spaces {:?}, Accessibility trusted {}, layer renderer {}",
                skylight::visible_spaces()
                    .map(|spaces| spaces.ids)
                    .unwrap_or_default(),
                skylight::ax_trusted(),
                border::supported()
            );
            Config::load(&home, path.as_deref(), &options, legacy)?;
            return Ok(());
        }
        Some("status") => {
            println!("stopped");
            return Ok(());
        }
        Some("start") => {
            return Err(
                "run riftborders in the foreground or use brew services start riftborders".into(),
            );
        }
        None => {}
        _ => return Err("Rift Borders is not running".into()),
    }
    let Some(_instance) = commands::instance_lock(&directory)? else {
        if path.is_none() && !options.is_empty() {
            let message = options.join("\0");
            let reply = commands::send(&socket, &message, true)?
                .ok_or("Rift Borders did not open its command socket")?;
            print_reply(reply);
            return Ok(());
        }
        return Err("another RiftBorders instance is running".into());
    };
    daemon::run(&home, path.as_deref(), &options, socket, legacy)
}
fn install_launch_agent() -> Result<()> {
    let escape = |path: PathBuf| -> Result<String> {
        Ok(path
            .to_str()
            .ok_or("path is not valid UTF-8")?
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&apos;"))
    };
    let executable = escape(std::env::current_exe()?.canonicalize()?)?;
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("HOME is not set")?);
    let directory = home.join("Library/LaunchAgents");
    std::fs::create_dir_all(&directory)?;
    std::fs::create_dir_all(home.join("Library/Logs"))?;
    let error_log = escape(home.join("Library/Logs/riftborders.log"))?;
    let path = directory.join("git.acsandmann.riftborders.plist");
    std::fs::write(
        &path,
        include_str!("../packaging/git.acsandmann.riftborders.plist")
            .replace("@EXECUTABLE@", &executable)
            .replace("@ERROR_LOG@", &error_log),
    )?;
    println!(
        "Installed {}. See README for launchctl commands.",
        path.display()
    );
    Ok(())
}
fn main() {
    if let Err(e) = objc2::rc::autoreleasepool(|_| run()) {
        eprintln!("riftborders: {e}");
        std::process::exit(1);
    }
}
