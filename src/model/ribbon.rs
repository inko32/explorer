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
        if let Some(req) = self.ribbon.framework().view().take_pending_native_popup() {
            self.open_ribbon_popup(req);
        }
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

    fn ribbon_popup_session(
        &self,
        req: crate::ribbon::NativePopupRequest,
    ) -> Option<iced_ribbon::widget::popup::PopupSession> {
        let theme = crate::ribbon::theme(
            self.dark,
            self.disabled_gray,
            self.scale_dpi(),
            self.focused,
        );
        let fonts = crate::ribbon::font_sizes(self);
        let measure = |text: &str, size: f32| {
            crate::text_metrics::measure(text, size, crate::fonts::primary()).0
        };
        iced_ribbon::widget::popup::PopupSession::new(
            self.ribbon.framework(),
            theme,
            fonts,
            req,
            &measure,
        )
    }

    fn paint_ribbon_popup(
        &self,
        session: &iced_ribbon::widget::popup::PopupSession,
    ) -> Option<crate::drag_paint::DragVisual> {
        crate::drag_paint::paint_ribbon_scene(
            &session.scene,
            &session.theme,
            self.scale_dpi(),
            self.dark,
        )
    }

    /// Host a ribbon popup request in a real Wayland `xdg_popup` anchored
    /// at the button (escaping the window edge instead of clamping inside).
    pub(crate) fn open_ribbon_popup(&mut self, req: crate::ribbon::NativePopupRequest) {
        // Replace any previous surface without clearing the marker the
        // widget just published for `req`.
        if let Some(wl) = &self.dnd_wl {
            wl.close_popup();
        }
        self.ribbon_popup = None;
        let Some(wl) = &self.dnd_wl else { return };
        let Some(session) = self.ribbon_popup_session(req) else {
            self.ribbon.framework().view().close_native_popup();
            return;
        };
        let Some(visual) = self.paint_ribbon_popup(&session) else {
            self.ribbon.framework().view().close_native_popup();
            return;
        };
        let painted = self.scale_dpi().max(1.0);
        let system = if self.system_scale > 0.0 {
            self.system_scale
        } else {
            painted
        };
        let r = session.anchor;
        wl.open_popup(
            painted,
            system,
            crate::popup_wayland::PopupAnchor::Rect {
                x: r.x,
                y: r.y,
                w: r.width,
                h: r.height,
            },
            visual,
        );
        self.ribbon_popup = Some(session);
    }

    /// Re-paint an open ribbon popup, or recreate the surface when a
    /// nested dropdown/submenu changed its merged scene size.
    pub(crate) fn update_ribbon_popup(&mut self, resized: bool) {
        let Some(session) = &self.ribbon_popup else { return };
        let Some(visual) = self.paint_ribbon_popup(session) else {
            self.close_ribbon_popup(true);
            return;
        };
        let Some(wl) = &self.dnd_wl else { return };
        if resized {
            // size change: recreate at the same root anchor
            let painted = self.scale_dpi().max(1.0);
            let system = if self.system_scale > 0.0 {
                self.system_scale
            } else {
                painted
            };
            let r = session.anchor;
            wl.open_popup(
                painted,
                system,
                crate::popup_wayland::PopupAnchor::Rect {
                    x: r.x,
                    y: r.y,
                    w: r.width,
                    h: r.height,
                },
                visual,
            );
        } else {
            wl.update_popup(visual);
        }
    }

    /// Close the ribbon's off-window popup. `notify_host` is false when
    /// the compositor already dismissed it (`PopupDone`).
    pub(crate) fn close_ribbon_popup(&mut self, notify_host: bool) {
        let had = self.ribbon_popup.take().is_some();
        self.ribbon.framework().view().close_native_popup();
        if had && notify_host
            && let Some(wl) = &self.dnd_wl
        {
            wl.close_popup();
        }
    }

    pub(crate) fn ribbon_popup_motion(&mut self, pos: iced::Point) {
        let measure = |text: &str, size: f32| {
            crate::text_metrics::measure(text, size, crate::fonts::primary()).0
        };
        let mut events = Vec::new();
        let changed = match &mut self.ribbon_popup {
            Some(session) => {
                let (changed, ev) =
                    session.motion(pos, self.ribbon.framework(), &measure);
                events = ev;
                changed
            }
            None => false,
        };
        if changed {
            self.update_ribbon_popup(false);
        }
        for ev in events {
            self.dispatch_ribbon(ev);
        }
    }

    pub(crate) fn ribbon_popup_press(&mut self, pos: iced::Point) -> Task<Message> {
        let measure = |text: &str, size: f32| {
            crate::text_metrics::measure(text, size, crate::fonts::primary()).0
        };
        let Some(session) = &mut self.ribbon_popup else {
            return Task::none();
        };
        let old_size = session.scene.size;
        let (changed, events) = session.press(pos, self.ribbon.framework(), &measure);
        let resized = session.scene.size != old_size;
        if !session.is_open() {
            self.close_ribbon_popup(true);
        } else if changed {
            self.update_ribbon_popup(resized);
        }
        let mut tasks = Vec::new();
        for ev in events {
            tasks.push(self.on_ribbon(ev));
        }
        Task::batch(tasks)
    }

    pub(crate) fn ribbon_popup_escape(&mut self) -> Task<Message> {
        let measure = |text: &str, size: f32| {
            crate::text_metrics::measure(text, size, crate::fonts::primary()).0
        };
        if let Some(session) = &mut self.ribbon_popup {
            // Esc on a nested dropdown returns to the group panel;
            // Esc on the root panel closes the session.
            session.escape(self.ribbon.framework(), &measure);
            if !session.is_open() {
                self.close_ribbon_popup(true);
            } else {
                self.update_ribbon_popup(true);
            }
        }
        Task::none()
    }

    fn dispatch_ribbon(&mut self, ev: crate::ribbon::RibbonEvent) {
        self.ribbon.dispatch(&ev);
        let msgs = self.ribbon.take_messages();
        for m in msgs {
            let _ = self.update(m);
        }
    }

    /// Run a shell script via `sh -c` (`{cwd}`/`{selection}`
    /// placeholders expanded first).
    pub(crate) fn run_shell(&mut self, script: String) -> Task<Message> {
        let expanded = self.expand_placeholders(&script);
        match std::process::Command::new("sh")
            .arg("-c")
            .arg(expanded)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            Ok(_) => {}
            Err(e) => self.status = format!("shell: {e}"),
        }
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
