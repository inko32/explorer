//! Standalone Properties window: `explorer --props=<base64>`.
//!
//! Runs as its own process, like the file-operation dialogs
//! (`--fileop`): the explorer window stays usable, several property
//! windows can be open at once, and each one is a real top-level window
//! (taskbar entry, native frame, movable anywhere). The payload is
//! base64 of "light|dark\n" followed by one path per line.
//!
//! The window has its own fs workers; it reuses the `Props` model and
//! the dialog body from `dialog.rs`. Changes are applied with the same
//! jobs as the in-window dialog; the explorer picks them up through its
//! folder change check.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use iced::Widget as _;
use iced::widget::{column, container, text};
use iced::{Element, Length, Task};

use crate::file_ops_ui::b64;
use crate::fs::{self, FsEvent, Job};
use crate::model::props::{Props, PropsMsg};
use crate::model::{DialogMsg, Message};
use crate::ui_common::{bg, skin};

/// Start a properties window for `paths` (returns once spawned).
pub(crate) fn spawn(paths: &[PathBuf], dark: bool) -> std::io::Result<()> {
    let mut payload = String::from(if dark { "dark\n" } else { "light\n" });
    for p in paths {
        payload.push_str(&p.to_string_lossy());
        payload.push('\n');
    }
    // --render / --dpi reach the child through the environment
    // (ICED_BACKEND / EXPLORER_DPI are inherited)
    std::process::Command::new(std::env::current_exe()?)
        .arg(format!("--props={}", b64::encode(payload.as_bytes())))
        .spawn()
        .map(|_| ())
}

static FS_RX: OnceLock<Mutex<Option<fs::EventReceiver>>> = OnceLock::new();

fn fs_stream() -> fs::EventReceiver {
    FS_RX
        .get()
        .and_then(|m| m.lock().ok()?.take())
        .unwrap_or_else(|| iced::futures::channel::mpsc::unbounded().1)
}

struct PropsApp {
    sched: fs::Scheduler,
    p: Props,
    dark: bool,
    /// Attribute / rename jobs not acknowledged yet.
    pending: usize,
    /// OK was pressed: exit once `pending` reaches 0.
    close_when_done: bool,
    error: Option<String>,
}

impl PropsApp {
    fn new(paths: Vec<PathBuf>, dark: bool, sched: fs::Scheduler) -> Self {
        let id = sched.next_id();
        sched.send(Job::Stat { id, paths: paths.clone() });
        sched.send(Job::DirSize { id, paths: paths.clone() });
        if let [one] = paths.as_slice()
            && one.is_file()
        {
            sched.send(Job::Apps(one.clone()));
        }
        let is_volume = paths.len() == 1 && paths[0].parent().is_none();
        PropsApp { sched, p: Props::new(id, paths, is_volume), dark, pending: 0, close_when_done: false, error: None }
    }

    fn title(&self) -> String {
        match self.p.paths.as_slice() {
            [one] => {
                let name = one.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| one.display().to_string());
                format!("{name} Properties")
            }
            many => format!("{} items Properties", many.len()),
        }
    }

    fn skin(&self) -> skin::Skin {
        if self.dark { skin::dark() } else { skin::light() }
    }

    fn theme(&self) -> iced::Theme {
        if self.dark {
            iced::Theme::custom("win8-dark", skin::dark().palette())
        } else {
            iced::Theme::custom("win8-light", skin::light().palette())
        }
    }

    fn apply(&mut self, close: bool) -> Task<Message> {
        let (attrs, rename) = self.p.take_changes();
        if let Some(job) = attrs {
            self.sched.send(job);
            self.pending += 1;
        }
        // rename last: the attribute job still sees the old path
        if let Some(pair) = rename {
            let op = self.sched.next_id();
            self.sched.send(Job::Rename { op, pairs: vec![pair] });
            self.pending += 1;
        }
        if close {
            if self.pending == 0 {
                return iced::exit();
            }
            self.close_when_done = true;
        }
        Task::none()
    }

    /// An attribute / rename job finished.
    fn ack(&mut self, result: Result<(), String>) -> Task<Message> {
        self.pending = self.pending.saturating_sub(1);
        if let Err(e) = result {
            self.error = Some(e);
            self.close_when_done = false;
        }
        if self.pending > 0 {
            return Task::none();
        }
        if self.close_when_done {
            return iced::exit();
        }
        // Apply: show the new state
        self.sched.send(Job::Stat { id: self.p.id, paths: self.p.paths.clone() });
        Task::none()
    }
}

fn update(app: &mut PropsApp, msg: Message) -> Task<Message> {
    match msg {
        Message::FsEvent(ev) => match ev {
            FsEvent::Stat { id, items, space } if id == app.p.id => app.p.apply_stat(items, space),
            FsEvent::DirSize { id, totals, done } if id == app.p.id => {
                app.p.totals = Some(totals);
                app.p.totals_done = done;
            }
            FsEvent::Apps { path, apps } if app.p.paths.first() == Some(&path) => {
                app.p.opens_with = apps.iter().find(|a| a.is_default).map(|a| a.name.clone());
            }
            FsEvent::AttrsSet { result } => return app.ack(result),
            FsEvent::Renamed { result, .. } => return app.ack(result),
            _ => {}
        },
        Message::Dialog(DialogMsg::Props(PropsMsg::Apply)) => return app.apply(false),
        Message::Dialog(DialogMsg::Props(m)) => app.p.edit(m),
        Message::Dialog(DialogMsg::Accept) => return app.apply(true),
        Message::Dialog(DialogMsg::Cancel) => return iced::exit(),
        _ => {}
    }
    Task::none()
}

fn view(app: &PropsApp) -> Element<'_, Message> {
    let skin = app.skin();
    let body = crate::dialog::properties(&app.p, skin);
    let content: Element<'_, Message> = match &app.error {
        Some(e) => column![
            text(e.clone()).size(12).color(iced::Color::from_rgb(0.8, 0.1, 0.1)),
            body,
        ]
        .spacing(10)
        .boxed(),
        None => body,
    };
    container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(16)
        .style(bg(skin.menu_bg))
        .boxed()
}

pub fn run(arg: &str) -> iced::Result {
    let Some(text) = b64::decode(arg).and_then(|b| String::from_utf8(b).ok()) else {
        eprintln!("--props: invalid payload");
        std::process::exit(2);
    };
    let mut lines = text.lines();
    let dark = lines.next() == Some("dark");
    let paths: Vec<PathBuf> = lines.filter(|l| !l.is_empty()).map(PathBuf::from).collect();
    if paths.is_empty() {
        eprintln!("--props: no paths");
        std::process::exit(2);
    }
    let (sched, rx) = match fs::spawn() {
        Ok(v) => v,
        Err(e) => {
            eprintln!("--props: cannot start the file system workers: {e}");
            std::process::exit(1);
        }
    };
    let _ = FS_RX.set(Mutex::new(Some(rx)));
    let boot = std::sync::Arc::new(Mutex::new(Some(PropsApp::new(paths, dark, sched))));
    iced::application(
        move || {
            let app = boot.lock().expect("props boot lock").take().expect("props window booted twice");
            (app, Task::none())
        },
        update,
        view,
    )
    .font(crate::fonts::default_font())
    .title(|app: &PropsApp| app.title())
    .theme(|app: &PropsApp| app.theme())
    .subscription(|_app: &PropsApp| {
        iced::Subscription::batch([
            iced::Subscription::run(fs_stream).map(Message::FsEvent),
            // Escape = Cancel (Enter in the name box = OK, via on_submit)
            iced::event::listen_with(|event, _status, _window| match event {
                iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                    key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                    ..
                }) => Some(Message::Dialog(DialogMsg::Cancel)),
                _ => None,
            }),
        ])
    })
    .window(iced::window::Settings {
        size: iced::Size::new(480.0, 600.0),
        min_size: Some(iced::Size::new(360.0, 320.0)),
        resizable: true,
        ..Default::default()
    })
    .run()
}
