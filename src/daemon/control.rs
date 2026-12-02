use super::*;

impl State {
    pub(super) fn command(&mut self, message: &str) -> Result<String> {
        match message {
            "status" | "doctor" => {
                return Ok(format!(
                    "running (pid {}, focused WID {}, notifications {:#x})",
                    std::process::id(),
                    self.focus.id,
                    self.notifications.capabilities
                ));
            }
            "config" => return Ok(format!("{:#?}", self.config)),
            "stop" => {
                request(commands::STOP);
                return Ok(String::new());
            }
            "reload" => {
                self.config = Config::read(&self.path, self.explicit, &self.options, self.legacy)?
            }
            reset if reset.starts_with("reset=") => {
                self.overrides.remove(&reset[6..].parse::<u32>()?);
            }
            _ => {
                let message = match message {
                    "enable" => "enabled=on",
                    "disable" => "enabled=off",
                    other => other,
                };
                let update = self.config.apply(message.split_terminator('\0'))?;
                if let Some(id) = update.window {
                    if update.style == Style::default() {
                        return Err("apply-to requires a style option".into());
                    }
                    let owner = visible_windows(&self.config, &self.spaces, &[id])
                        .and_then(|targets| targets.into_iter().find(|target| target.id == id))
                        .map(|target| target.owner)
                        .ok_or_else(|| {
                            if owner_of(id).is_none() {
                                "window no longer exists"
                            } else {
                                "window is unavailable or ineligible"
                            }
                        })?;
                    let entry = self.overrides.entry(id).or_insert((owner, Style::default()));
                    if entry.0 != owner {
                        *entry = (owner, Style::default());
                    }
                    entry.1 = update.style.resolve(entry.1);
                }
            }
        }
        // Runtime global settings intentionally last until reload; window overrides last until destruction.
        request(RESCAN | FOCUS | ORDER);
        Ok(String::new())
    }
}
