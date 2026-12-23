//! The Dock's side of the desktop: starts `mako-desktop.exe` while the desktop is on, tells it
//! what changes, and starts it again when it fails.

use std::ffi::OsString;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use shell_core::Appearance;
use shell_ipc::{DesktopMessage, default_desktop_pipe_name, once_it_listens, send_desktop_message};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// How often a desktop that fails is started again: after that, Explorer keeps its own.
const MOST_STARTS: usize = 4;
const STARTS_WITHIN: Duration = Duration::from_secs(60);
/// How long one that was told to go has for it.
const GOES_WITHIN: Duration = Duration::from_millis(1500);
/// How long a desktop that is starting has to listen on its pipe.
const LISTENS_WITHIN: Duration = Duration::from_secs(2);

enum Order {
    Show(Box<Appearance>),
    Stop,
    /// The process that was started is gone.
    Gone,
}

/// Runs the desktop for as long as it lives, and as `apply` says.
pub struct DesktopService {
    orders: Sender<Order>,
    worker: Option<JoinHandle<()>>,
}

impl DesktopService {
    /// `config`: the `dock.json` the Dock uses.
    pub fn start(config: PathBuf, appearance: Appearance) -> Self {
        let (orders, inbox) = channel();
        let own = orders.clone();
        let worker = std::thread::Builder::new()
            .name("mako-desktop-service".into())
            .spawn(move || Keeper::new(config, own).run(&inbox))
            .ok();
        let this = Self { orders, worker };
        this.apply(appearance);
        this
    }

    /// The appearance changed, the desktop's options among it.
    pub fn apply(&self, appearance: Appearance) {
        let _ = self.orders.send(Order::Show(Box::new(appearance)));
    }
}

impl Drop for DesktopService {
    fn drop(&mut self) {
        let _ = self.orders.send(Order::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// When the desktop was started, to tell one that keeps failing.
#[derive(Default)]
struct Starts(Vec<Instant>);

impl Starts {
    /// Whether it may be started once more at `now`.
    fn allow(&mut self, now: Instant) -> bool {
        self.0.retain(|at| now.duration_since(*at) < STARTS_WITHIN);
        if self.0.len() >= MOST_STARTS {
            return false;
        }
        self.0.push(now);
        true
    }
}

struct Keeper {
    config: PathBuf,
    orders: Sender<Order>,
    shown: Option<Appearance>,
    running: bool,
    starts: Starts,
}

impl Keeper {
    fn new(config: PathBuf, orders: Sender<Order>) -> Self {
        Self {
            config,
            orders,
            shown: None,
            running: false,
            starts: Starts::default(),
        }
    }

    fn is_on(&self) -> bool {
        self.shown.is_some_and(|shown| shown.desktop.enabled)
    }

    fn run(mut self, inbox: &Receiver<Order>) {
        while let Ok(first) = inbox.recv() {
            // While a slider is dragged, only the newest counts.
            let mut orders = vec![first];
            orders.extend(inbox.try_iter());
            let newest = orders
                .iter()
                .rposition(|order| matches!(order, Order::Show(_)));
            for (n, order) in orders.into_iter().enumerate() {
                match order {
                    Order::Show(appearance) if Some(n) == newest => self.show(*appearance),
                    Order::Show(_) => {}
                    Order::Gone => {
                        self.running = false;
                        if self.is_on() {
                            self.begin();
                        }
                    }
                    Order::Stop => {
                        if self.running {
                            tell(&DesktopMessage::Quit);
                            wait_gone(inbox);
                        }
                        return;
                    }
                }
            }
        }
    }

    fn show(&mut self, appearance: Appearance) {
        let turned_on = appearance.desktop.enabled && !self.is_on();
        self.shown = Some(appearance);
        if turned_on {
            // By hand: what failed before is forgiven.
            self.starts = Starts::default();
        }
        if self.running {
            // Turned off, it goes by itself; turned on again before it went, it starts anew.
            tell(&DesktopMessage::AppearanceChanged { appearance });
        } else if turned_on {
            self.begin();
        }
    }

    fn begin(&mut self) {
        if !self.starts.allow(Instant::now()) {
            crate::shell_diag("desktop: gave up after it failed several times");
            return;
        }
        let Some(wait) = spawn(&self.config) else {
            crate::shell_diag("desktop: mako-desktop.exe did not start");
            return;
        };
        self.running = true;
        let orders = self.orders.clone();
        let _ = std::thread::Builder::new()
            .name("mako-desktop-wait".into())
            .spawn(move || {
                wait();
                let _ = orders.send(Order::Gone);
            });
        // `dock.json` is written a moment after a change, so it may not say yet what is chosen.
        if let Some(appearance) = self.shown {
            tell(&DesktopMessage::AppearanceChanged { appearance });
        }
    }
}

/// Waits for the process to go, and no longer than the Dock can wait.
fn wait_gone(inbox: &Receiver<Order>) {
    let until = Instant::now() + GOES_WITHIN;
    loop {
        match inbox.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(Order::Gone) | Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                return;
            }
            Ok(_) => {}
        }
    }
}

/// A desktop that is only just starting does not listen yet, and is given a moment.
fn tell(message: &DesktopMessage) {
    let pipe = default_desktop_pipe_name();
    let _ = once_it_listens(LISTENS_WITHIN, || send_desktop_message(&pipe, message));
}

/// Starts the desktop, and gives what waits until it is gone.
fn spawn(config: &Path) -> Option<Box<dyn FnOnce() + Send>> {
    let exe = std::env::current_exe()
        .ok()?
        .with_file_name("mako-desktop.exe");
    let args: [OsString; 5] = [
        "--parent".into(),
        std::process::id().to_string().into(),
        "--config".into(),
        config.into(),
        "--on".into(),
    ];
    // Files are dragged to and from it, which Windows allows between equals only.
    if crate::elevation::is_elevated() {
        let process = crate::elevation::spawn_as_user(&exe, &args)?;
        return Some(Box::new(move || process.wait()));
    }
    let mut child = Command::new(exe)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .ok()?;
    Some(Box::new(move || drop(child.wait())))
}

/// Has `shell-recovery.exe` show Explorer's icons again when this process dies, however it does.
pub(super) fn arm_recovery() {
    let recovery = std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name("shell-recovery.exe"))
        .filter(|exe| exe.is_file());
    if let Some(recovery) = recovery {
        let _ = Command::new(recovery)
            .arg("--watch-pid")
            .arg(std::process::id().to_string())
            .arg("--restore-desktop-icons")
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_desktop_that_keeps_failing_is_left_alone_and_one_that_failed_once_is_not() {
        let mut starts = Starts::default();
        let now = Instant::now();
        for n in 0..MOST_STARTS {
            assert!(starts.allow(now + Duration::from_secs(n as u64)));
        }
        assert!(!starts.allow(now + Duration::from_secs(10)));
        assert!(starts.allow(now + STARTS_WITHIN + Duration::from_secs(1)));
    }
}
