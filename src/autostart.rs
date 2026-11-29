//! Starting SuperWhatsapp in the tray when the person logs in, through
//! fastframe-autostart.
//!
//! The platform's own login-item record is the only state: Settings reads it
//! back rather than keeping a copy that could disagree with it. Every read and
//! change may block (`SMAppService`, the registry, the Flatpak portal, which can
//! ask the person first), so each runs on a thread of its own.

use std::sync::mpsc::{Receiver, TryRecvError};

use fastframe_autostart::{Autostart, Start, State};

fn autostart() -> Autostart {
    Autostart::new("superwhatsapp", "SuperWhatsapp")
}

/// The login item of installs from before the rename. On Linux its entry
/// is named by the id; macOS names it by the bundle and Windows by the
/// name, which have not changed.
#[cfg(target_os = "linux")]
fn previous_autostart() -> Autostart {
    Autostart::new(crate::migration::PREVIOUS_AUTOSTART_ID, "SuperWhatsapp")
}

/// An older install's login item becomes SuperWhatsapp's (REQ-SUPERWA-005).
#[cfg(target_os = "linux")]
fn move_previous_entry() {
    let old = previous_autostart();
    let start = match old.state() {
        State::On(start) | State::NeedsApproval(start) => start,
        _ => return,
    };
    match autostart().set(Some(start)) {
        Ok(_) => {
            if let Err(error) = old.set(None) {
                log::warn!("could not remove the old login item: {error}");
            }
        }
        Err(error) => log::info!("the old login item stays: {error}"),
    }
}

/// What a finished read or change found.
#[derive(Debug)]
pub struct Outcome {
    /// The login item as the platform has it now, or why it could not be
    /// changed.
    pub state: Result<State, String>,
    /// Whether the person asked for the change, rather than a read at start.
    pub changed: bool,
}

/// The one read or change of the login item in flight.
#[derive(Default)]
pub struct LoginItem {
    job: Option<Receiver<Outcome>>,
}

impl LoginItem {
    /// Reads the login item, after moving an older macOS registration over.
    pub fn read(&mut self, wake: impl Fn() + Send + 'static) {
        self.spawn(
            move || {
                #[cfg(target_os = "macos")]
                move_launch_agent();
                #[cfg(target_os = "macos")]
                move_previous_bundle_agent();
                #[cfg(target_os = "linux")]
                move_previous_entry();
                Outcome {
                    state: Ok(autostart().state()),
                    changed: false,
                }
            },
            wake,
        );
    }

    /// Starts SuperWhatsapp in the tray at login, or not at all.
    pub fn set(&mut self, enabled: bool, wake: impl Fn() + Send + 'static) {
        self.spawn(
            move || Outcome {
                state: autostart()
                    .set(enabled.then_some(Start::Hidden))
                    .map_err(|error| error.to_string()),
                changed: true,
            },
            wake,
        );
    }

    fn spawn(
        &mut self,
        work: impl FnOnce() -> Outcome + Send + 'static,
        wake: impl Fn() + Send + 'static,
    ) {
        let (sender, receiver) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("login-item".into())
            .spawn(move || {
                let _ = sender.send(work());
                wake();
            });
        match spawned {
            Ok(_) => self.job = Some(receiver),
            Err(error) => log::warn!("could not read the login item: {error}"),
        }
    }

    /// The finished read or change, if there is one.
    pub fn poll(&mut self) -> Option<Outcome> {
        match self.job.as_ref()?.try_recv() {
            Ok(outcome) => {
                self.job = None;
                Some(outcome)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.job = None;
                None
            }
        }
    }
}

/// Whether Settings offers the switch, and where it stands: `None` where this
/// installation cannot start at login.
pub fn switch(state: State) -> Option<bool> {
    match state {
        State::Unsupported => None,
        State::Off => Some(false),
        State::On(_) | State::NeedsApproval(_) => Some(true),
    }
}

/// Releases 0.19 and earlier wrote their own LaunchAgent. Registers the bundled
/// agent in its place and deletes the old file, once; a copy that cannot
/// register (one run outside its bundle) leaves the file as it is.
#[cfg(target_os = "macos")]
fn move_launch_agent() {
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let old = std::path::Path::new(&home)
        .join("Library/LaunchAgents")
        .join(crate::migration::PREVIOUS_LAUNCH_AGENT);
    if !old.is_file() {
        return;
    }
    match autostart().set(Some(Start::Hidden)) {
        Ok(_) => {
            if let Err(error) = std::fs::remove_file(&old) {
                log::warn!("could not remove the old login item: {error}");
            }
        }
        Err(error) => log::info!("the old login item stays: {error}"),
    }
}

/// The launchd label of the start-at-login agent of the bundle `id`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn agent_label(id: &str) -> String {
    format!("{id}.autostart")
}

/// Releases before 0.21.1-beta.16 were bundled as `me.paolino.fastsapp`, and
/// their start-at-login agent opens that ID, which no app has any more.
/// While that agent is still loaded, SuperWhatsapp registers its own agent in
/// its place and stops the old one (REQ-SUPERWA-008). A copy that cannot
/// register (one run outside its bundle) leaves it as it is.
#[cfg(target_os = "macos")]
fn move_previous_bundle_agent() {
    let Some(uid) = current_uid() else {
        return;
    };
    let target = format!(
        "gui/{uid}/{}",
        agent_label(crate::migration::PREVIOUS_BUNDLE_ID)
    );
    let loaded = std::process::Command::new("/bin/launchctl")
        .args(["print", &target])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    if !loaded {
        return;
    }
    match autostart().set(Some(Start::Hidden)) {
        Ok(_) => {
            let stopped = std::process::Command::new("/bin/launchctl")
                .args(["bootout", &target])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
            if !stopped.is_ok_and(|status| status.success()) {
                log::warn!("could not stop the old login item {target}");
            }
        }
        Err(error) => log::info!("the old login item stays: {error}"),
    }
}

#[cfg(target_os = "macos")]
fn current_uid() -> Option<String> {
    let output = std::process::Command::new("/usr/bin/id")
        .arg("-u")
        .output()
        .ok()?;
    let uid = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (!uid.is_empty() && uid.bytes().all(|b| b.is_ascii_digit())).then_some(uid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_old_login_item_is_found_by_the_label_its_bundle_gave_it() {
        assert_eq!(
            agent_label(crate::migration::PREVIOUS_BUNDLE_ID),
            "me.paolino.fastsapp.autostart"
        );
        let agent = fastframe_autostart::macos_agent_plist(
            crate::migration::PREVIOUS_BUNDLE_ID,
            fastframe_autostart::START_HIDDEN,
        );
        assert!(agent.contains("<string>me.paolino.fastsapp.autostart</string>"));
    }

    #[test]
    fn the_switch_shows_only_where_superwhatsapp_can_start_at_login() {
        assert_eq!(switch(State::Unsupported), None);
        assert_eq!(switch(State::Off), Some(false));
        assert_eq!(switch(State::On(Start::Hidden)), Some(true));
        assert_eq!(switch(State::NeedsApproval(Start::Hidden)), Some(true));
        assert_eq!(switch(State::On(Start::Window)), Some(true));
    }
}
