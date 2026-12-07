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
    /// Split pane `route_id`, if it still has the focus.
    Split {
        route_id: usize,
        down: bool,
    },
    Reconnect(usize),
    Group(String),
    Reopen(Vec<SavedTab>),
    /// The restore of the last launch's tabs.
    Restore(SavedTabs),
}

type Answer = Result<SftpAuth, String>;

struct Waiting {
    requests: Vec<(String, SecretRequest, Option<Answer>)>,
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
        let mut requests: Vec<(String, SecretRequest, Option<Answer>)> = Vec::new();
        for &id in ids {
            let asked = requests.iter().any(|(h, ..)| h == id);
            if asked || self.launches.answer(id).is_some() {
                continue;
            }
            let Some(host) = self.host_row(id) else {
                continue;
            };
            if let Some(request) = self.host_store.request_secret(host) {
                requests.push((id.to_string(), request, None));
            }
        }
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
            for (_, request, answer) in &mut waiting.requests {
                if answer.is_none() {
                    *answer = request.poll();
                }
            }
            if waiting.requests.iter().all(|(.., a)| a.is_some()) {
                due.push(self.launches.waiting.remove(index));
            } else {
                index += 1;
            }
        }
        let ran = !due.is_empty();
        for Waiting { requests, launch } in due {
            self.launches.ready = requests
                .into_iter()
                .filter_map(|(id, _, answer)| Some((id, answer?)))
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
            Launch::Split { route_id, down } => {
                if self.context_manager.current().route_id == route_id {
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
