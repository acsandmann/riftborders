use super::*;

impl State {
    pub(super) fn command(&mut self, message: &str) -> Result<String> {
        match message {
            "status" | "doctor" => {
                return Ok(format!(
                    "running (pid {}, focused WID {}, notifications {:#x})",
                    std::process::id(),
                    self.focus.id,
                    self.notifications.capabilities()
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
                    self.apply_window_style(id, update.style)?;
                }
            }
        }
        // Runtime global settings intentionally last until reload; window overrides last until destruction.
        request(RESCAN | FOCUS | ORDER);
        Ok(String::new())
    }

    fn apply_window_style(&mut self, id: u32, style: Style) -> Result<()> {
        if style == Style::default() {
            return Err("apply-to requires a style option".into());
        }
        let target = visible_windows(&self.config, &self.spaces, &[id])
            .and_then(|targets| targets.into_iter().find(|target| target.id == id));
        let Some(target) = target else {
            return Err(if owner_of(id).is_some() {
                "window is unavailable or ineligible"
            } else {
                "window no longer exists"
            }
            .into());
        };
        let previous = self.overrides.get(&id).filter(|(owner, _)| *owner == target.owner);
        let style = previous.map_or(style, |(_, base)| style.resolve(*base));
        self.overrides.insert(id, (target.owner, style));
        Ok(())
    }
}
