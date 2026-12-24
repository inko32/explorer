//! Ribbon commanding update logic: the context the ribbon evaluates
//! against and the framework event round-trip. The `handle` match
//! delegates here.

use iced::Task;

use crate::fs;

use super::explorer::Explorer;
use super::message::Message;

impl Explorer {
    /// IUICommandHandler::Execute round-trip: the handler queued
    /// explorer messages; run them through the MVU loop.
    pub(crate) fn on_ribbon(&mut self, ev: crate::ribbon::RibbonEvent) -> Task<Message> {
        self.ribbon.dispatch(&ev);
        let msgs = self.ribbon.take_messages();
        let mut tasks = Vec::new();
        for m in msgs {
            tasks.push(self.update(m));
        }
        Task::batch(tasks)
    }

    /// Open a terminal in the current folder: `$TERMINAL` first, then
    /// the usual emulators (Windows: Windows Terminal, then cmd).
    pub(crate) fn open_terminal(&mut self) -> Task<Message> {
        let cwd = self.cwd.clone();
        #[cfg(windows)]
        let candidates: Vec<Vec<String>> = vec![
            vec!["wt".into(), "-d".into(), cwd.to_string_lossy().into_owned()],
            vec!["cmd".into(), "/C".into(), "start".into(), "cmd".into()],
        ];
        #[cfg(not(windows))]
        let candidates: Vec<Vec<String>> = {
            let mut v: Vec<Vec<String>> = Vec::new();
            if let Ok(t) = std::env::var("TERMINAL")
                && !t.trim().is_empty()
            {
                v.push(vec![t]);
            }
            v.extend(
                [
                    &["x-terminal-emulator"][..],
                    &["konsole"],
                    &["gnome-terminal"],
                    &["xfce4-terminal"],
                    &["kitty"],
                    &["alacritty"],
                    &["foot"],
                    &["xterm"],
                ]
                .iter()
                .map(|a| a.iter().map(|s| s.to_string()).collect()),
            );
            v
        };
        for argv in candidates {
            let mut cmd = std::process::Command::new(&argv[0]);
            cmd.args(&argv[1..])
                .current_dir(&cwd)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            if let Ok(child) = cmd.spawn() {
                reap(child);
                return Task::none();
            }
        }
        self.status = "No terminal found (set $TERMINAL)".into();
        Task::none()
    }

    /// The context the ribbon commanding layer evaluates against:
    /// contextual-tab availability + enablement rules.
    pub fn context(&self) -> crate::ribbon::Context {
        let sel_has = |f: &dyn Fn(&fs::Entry) -> bool| {
            self.selected
                .iter()
                .filter_map(|&i| self.entries.get(i))
                .any(f)
        };
        let has_image = sel_has(&|e: &fs::Entry| fs::is_image_name(&e.name));
        crate::ribbon::Context {
            is_drive: self.cwd.parent().is_none()
                || self.volumes.iter().any(|v| v.mount == self.cwd),
            inside_archive: fs::archive::resolve(&self.cwd).is_some(),
            has_archive: sel_has(&|e: &fs::Entry| fs::archive::is_archive_path(&e.path)),
            has_image,
            has_selection: !self.selected.is_empty(),
            searching: self.search_active || self.search.is_some(),
        }
    }

    // ---- context menus ----
}

/// Wait for a spawned child on a throwaway thread so it never lingers
/// as a zombie until explorer exits.
fn reap(mut child: std::process::Child) {
    let _ = std::thread::Builder::new()
        .name("explorer-reap".into())
        .spawn(move || {
            let _ = child.wait();
        });
}
