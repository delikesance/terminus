//! Opening a session needs the host's secret, which the store worker holds.
//! The UI thread does not wait for it: the action is set aside and run again
//! from the top once every answer is in.

use super::Screen;
use crate::hosts::{HostRow, SecretRequest, SftpAuth, SECRET_TIMEOUT};
use rio_backend::clipboard::Clipboard;
use terminus_core::saved_tabs::{SavedTab, SavedTabs};

/// The action to run again.
pub(super) enum Launch {
    OpenHost(String),
    AddSession(String),
    NewTab(String),
    /// Split the focused pane, if it is still on that host.
    Split {
        host_id: String,
        down: bool,
    },
    Reconnect(usize),
    Group(String),
    Reopen(Vec<SavedTab>),
    /// The restore of the last launch's tabs.
    Restore(SavedTabs),
}

type Answer = Result<SftpAuth, String>;

/// A host's secret: still asked for, or already answered.
enum Slot<R> {
    Asked(R),
    Answered(Answer),
}

/// What an action on `ids` waits for, given the answers already `ready`; empty
/// when nothing has to be asked. `ask` returns `None` for a host needing none.
fn plan<R>(
    ids: &[&str],
    ready: &[(String, Answer)],
    mut ask: impl FnMut(&str) -> Option<R>,
) -> Vec<(String, Slot<R>)> {
    let mut slots: Vec<(String, Slot<R>)> = Vec::new();
    let mut asked = false;
    for &id in ids {
        if slots.iter().any(|(h, _)| h == id) {
            continue;
        }
        if let Some((_, answer)) = ready.iter().find(|(h, _)| h == id) {
            slots.push((id.to_string(), Slot::Answered(answer.clone())));
        } else if let Some(request) = ask(id) {
            slots.push((id.to_string(), Slot::Asked(request)));
            asked = true;
        }
    }
    if !asked {
        slots.clear();
    }
    slots
}

struct Waiting {
    requests: Vec<(String, Slot<SecretRequest>)>,
    launch: Launch,
}

#[derive(Default)]
pub(super) struct PendingLaunches {
    waiting: Vec<Waiting>,
    /// Answers for the action being run again; empty the rest of the time.
    ready: Vec<(String, Answer)>,
}

impl PendingLaunches {
    fn answer(&self, id: &str) -> Option<&Answer> {
        self.ready.iter().find(|(h, _)| h == id).map(|(_, a)| a)
    }
}

impl Screen<'_> {
    /// Ask for what the hosts among `ids` need. True when `launch` was set
    /// aside and the caller must stop here.
    pub(super) fn await_secrets(
        &mut self,
        ids: &[&str],
        launch: impl FnOnce() -> Launch,
    ) -> bool {
        let requests = plan(ids, &self.launches.ready, |id| {
            self.host_row(id)
                .and_then(|host| self.host_store.request_secret(host))
        });
        if requests.is_empty() {
            return false;
        }
        self.launches.waiting.push(Waiting {
            requests,
            launch: launch(),
        });
        // A worker that never answers must still reach the timeout.
        if let Some(wake) = self.sftp_wake.clone() {
            std::thread::spawn(move || {
                std::thread::sleep(SECRET_TIMEOUT + SECRET_TIMEOUT / 20);
                wake();
            });
        }
        true
    }

    pub(super) fn host_row(&self, id: &str) -> Option<&HostRow> {
        self.host_store.hosts().iter().find(|host| host.id == id)
    }

    /// The secret of `host`, once [`Self::await_secrets`] has obtained it.
    pub(super) fn ready_secret(&self, host: &HostRow) -> Answer {
        if host.auth_method == "gssapi" {
            return Ok((None, None));
        }
        self.launches
            .answer(&host.id)
            .cloned()
            .unwrap_or_else(|| Err(format!("{}: try again", host.name)))
    }

    /// Run the actions whose secrets have all arrived. True when one ran.
    pub fn resume_launches(&mut self, clipboard: &mut Clipboard) -> bool {
        let mut due = Vec::new();
        let mut index = 0;
        while index < self.launches.waiting.len() {
            let waiting = &mut self.launches.waiting[index];
            for (_, slot) in &mut waiting.requests {
                if let Slot::Asked(request) = slot {
                    if let Some(answer) = request.poll() {
                        *slot = Slot::Answered(answer);
                    }
                }
            }
            let answered = |(_, s): &(_, _)| matches!(s, Slot::Answered(_));
            if waiting.requests.iter().all(answered) {
                due.push(self.launches.waiting.remove(index));
            } else {
                index += 1;
            }
        }
        let ran = !due.is_empty();
        for Waiting { requests, launch } in due {
            self.launches.ready = requests
                .into_iter()
                .filter_map(|(id, slot)| match slot {
                    Slot::Answered(answer) => Some((id, answer)),
                    Slot::Asked(_) => None,
                })
                .collect();
            self.run_launch(launch, clipboard);
            self.launches.ready.clear();
        }
        ran
    }

    fn run_launch(&mut self, launch: Launch, clipboard: &mut Clipboard) {
        match launch {
            Launch::OpenHost(id) => {
                self.chrome.panel.error = self.open_host_session(&id, clipboard).err();
            }
            Launch::AddSession(id) => {
                self.chrome.panel.error = self.add_host_session(&id, clipboard).err();
            }
            Launch::NewTab(id) => self.create_tab_for(id, clipboard),
            Launch::Split { host_id, down } => {
                if self.context_manager.current().host_id.as_deref() == Some(&host_id) {
                    self.split_focused(down);
                }
            }
            Launch::Reconnect(route_id) => self.run_lost_session_action(
                terminus_ui::ChromeAction::ReconnectSession(route_id),
                clipboard,
            ),
            Launch::Group(id) => {
                self.chrome.panel.error = self.open_group_sessions(&id, clipboard).err();
            }
            Launch::Reopen(tabs) => {
                self.reopen_saved_tabs(tabs, clipboard);
            }
            Launch::Restore(saved) => self.open_saved_tabs(saved, clipboard),
        }
        self.mark_dirty();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A group that gained a host while waiting must not ask for each half in
    /// turn for ever: the next wait keeps what is already known.
    #[test]
    fn asking_for_a_newcomer_keeps_the_answers_already_known() {
        let ready = vec![("a".to_string(), Ok(Default::default()))];
        let slots = plan(&["a", "c"], &ready, |_| Some(()));
        let ids: Vec<&str> = slots.iter().map(|(h, _)| h.as_str()).collect();
        assert_eq!(ids, ["a", "c"]);
        assert!(matches!(slots[0].1, Slot::Answered(_)));
        assert!(matches!(slots[1].1, Slot::Asked(())));
    }

    #[test]
    fn nothing_to_ask_means_nothing_to_wait_for() {
        let ready = vec![("a".to_string(), Ok(Default::default()))];
        assert!(plan(&["a", "local"], &ready, |_| None::<()>).is_empty());
    }
}
