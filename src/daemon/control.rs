use super::*;
use crate::commands::Request;
use crate::config::Update;

impl State {
    pub(super) fn command(&mut self, message: &str) -> Result<String> {
        match Request::named(message) {
            Some(Request::Status) => {
                return Ok(format!(
                    "running (pid {}, focused WID {}, notifications {:#x})",
                    std::process::id(),
                    self.focus.id.unwrap_or(0),
                    self.notifications.capabilities()
                ));
            }
            Some(Request::Config) => return Ok(format!("{:#?}", self.config)),
            Some(Request::Stop) => {
                request(commands::STOP);
                return Ok(String::new());
            }
            Some(Request::Reload) => {
                self.config = self.source.read()?;
                self.resolve_overrides()?;
            }
            Some(Request::Enable(enabled)) => self.config.enabled = enabled,
            None if let Some(id) = message.strip_prefix("reset=") => {
                self.overrides.remove(&id.parse()?);
            }
            None => match Update::parse(message.split_terminator('\0'))? {
                Update::Global(settings) => {
                    self.config.apply(settings)?;
                    self.resolve_overrides()?;
                }
                Update::Window(id, patch) => {
                    let base = self.config.style;
                    let style = base.patched(&patch)?;
                    let target = visible_window(&self.config, &self.spaces, id)
                        .map_err(|()| "window observation failed")?
                        .ok_or("window is unavailable or ineligible")?;
                    match self.overrides.get_mut(&id).filter(|entry| entry.owner == target.owner) {
                        Some(entry) => {
                            entry.style = entry.style.patched(&patch)?;
                            entry.patch.extend(patch);
                        }
                        None => {
                            self.overrides.insert(id, Override {
                                owner: target.owner,
                                patch,
                                style,
                            });
                        }
                    }
                }
            },
        }
        request(RESCAN | FOCUS | ORDER);
        Ok(String::new())
    }

    fn resolve_overrides(&mut self) -> Result<()> {
        for entry in self.overrides.values_mut() {
            entry.style = self.config.style.patched(&entry.patch)?;
        }
        Ok(())
    }
}
