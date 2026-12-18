//! What other apps notify of, when Windows lets Mako know: the user has to allow it in Windows'
//! privacy settings, which Mako neither changes nor goes around.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

use shell_core::IconBitmap;
use windows::Foundation::{Size, TypedEventHandler};
use windows::UI::Notifications::Management::{
    UserNotificationListener, UserNotificationListenerAccessStatus,
};
use windows::UI::Notifications::{
    NotificationKinds, UserNotification, UserNotificationChangedEventArgs,
};
use windows::core::HSTRING;

use crate::elevation::open_as_user;
use crate::system_status::{decode_picture, read_picture};
use crate::tracker::ComStaGuard;

/// How often it is looked at whether the user allowed it meanwhile.
const ALLOWED_YET: Duration = Duration::from_secs(20);
/// How often they are looked at where Windows does not say when there is one.
const LOOKS_EVERY: Duration = Duration::from_millis(1500);

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Notice {
    pub id: u32,
    /// Who notifies: what it is called, and what opens it.
    pub app: String,
    pub app_id: String,
    pub title: String,
    pub body: String,
    pub icon: Option<IconBitmap>,
}

impl Notice {
    /// Its lines: the first is the title, the rest of them the body.
    fn of(id: u32, app: String, app_id: String, lines: Vec<String>) -> Option<Self> {
        let mut lines = lines
            .into_iter()
            .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|line| !line.is_empty());
        let title = lines.next()?;
        let body = lines.collect::<Vec<_>>().join(" · ");
        Some(Self { id, app, app_id, title, body, icon: None })
    }

    fn read(notification: &UserNotification) -> Option<Self> {
        let id = notification.Id().ok()?;
        let info = notification.AppInfo().ok()?;
        let shown = info.DisplayInfo().ok()?;
        let app = shown.DisplayName().map(|name| name.to_string_lossy()).unwrap_or_default();
        let app_id = info.AppUserModelId().map(|id| id.to_string_lossy()).unwrap_or_default();
        let binding = notification
            .Notification()
            .ok()?
            .Visual()
            .ok()?
            .GetBinding(&HSTRING::from("ToastGeneric"))
            .ok()?;
        let lines = binding
            .GetTextElements()
            .ok()?
            .into_iter()
            .filter_map(|line| Some(line.Text().ok()?.to_string_lossy()))
            .collect();
        let mut notice = Self::of(id, app, app_id, lines)?;
        notice.icon = shown
            .GetLogo(Size { Width: 48.0, Height: 48.0 })
            .ok()
            .and_then(|logo| read_picture(&logo))
            .and_then(|encoded| decode_picture(&encoded));
        Some(notice)
    }

    /// Opens the app it is of, as the user would.
    pub fn open(&self) {
        let target = format!("shell:AppsFolder\\{}", self.app_id);
        let id = self.id;
        let _ = std::thread::Builder::new().name("mako-island-open".into()).spawn(move || {
            if open_as_user(&target, "").is_ok() {
                forget(id);
            }
        });
    }

    /// Takes it out of Windows' own list as well.
    pub fn dismiss(&self) {
        let id = self.id;
        let _ = std::thread::Builder::new()
            .name("mako-island-dismiss".into())
            .spawn(move || forget(id));
    }
}

fn forget(id: u32) {
    let _com = ComStaGuard::init();
    let _ = UserNotificationListener::Current().and_then(|listener| listener.RemoveNotification(id));
}

/// Whether the user lets Mako read notifications.
pub(crate) fn allowed() -> bool {
    UserNotificationListener::Current()
        .and_then(|listener| listener.GetAccessStatus())
        .is_ok_and(|status| status == UserNotificationListenerAccessStatus::Allowed)
}

/// Tells of each new notification, until dropped.
pub(super) struct NoticeWatch {
    wake: Sender<()>,
    over: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl NoticeWatch {
    pub fn start(told: impl Fn(Notice) + Send + 'static) -> Option<Self> {
        let (wake, woken) = mpsc::channel::<()>();
        let over = Arc::new(AtomicBool::new(false));
        let (rings, ends) = (wake.clone(), Arc::clone(&over));
        let thread = std::thread::Builder::new()
            .name("mako-island-notices".into())
            .spawn(move || {
                let _com = ComStaGuard::init();
                let mut seen: Option<HashSet<u32>> = None;
                let mut told_of = None;
                let mut wait = Duration::ZERO;
                loop {
                    let _ = woken.recv_timeout(wait);
                    if ends.load(Ordering::Acquire) {
                        break;
                    }
                    let Some(listener) =
                        UserNotificationListener::Current().ok().filter(|_| allowed())
                    else {
                        // No longer allowed: it is told anew once it is again, and not twice.
                        stop_listening(told_of.take().flatten());
                        (seen, wait) = (None, ALLOWED_YET);
                        continue;
                    };
                    if told_of.is_none() {
                        told_of = Some(listen(&listener, &rings));
                    }
                    let quiet = told_of.flatten().is_some();
                    wait = if quiet { Duration::from_secs(60) } else { LOOKS_EVERY };
                    let Some(all) = listener
                        .GetNotificationsAsync(NotificationKinds::Toast)
                        .ok()
                        .and_then(|asked| asked.join().ok())
                    else {
                        continue;
                    };
                    let all: Vec<_> = all.into_iter().collect();
                    let ids: HashSet<u32> = all.iter().filter_map(|one| one.Id().ok()).collect();
                    // What was there before it began is no news.
                    if let Some(before) = seen.replace(ids) {
                        let new = all
                            .iter()
                            .filter(|one| one.Id().is_ok_and(|id| !before.contains(&id)));
                        new.filter_map(Notice::read).for_each(&told);
                    }
                }
                stop_listening(told_of.flatten());
            })
            .ok()?;
        Some(Self { wake, over, thread: Some(thread) })
    }
}

/// Has Windows ring `rings` for each, where it does that for an app with no package.
fn listen(listener: &UserNotificationListener, rings: &Sender<()>) -> Option<i64> {
    let rings = rings.clone();
    listener
        .NotificationChanged(&TypedEventHandler::<
            UserNotificationListener,
            UserNotificationChangedEventArgs,
        >::new(move |_, _| {
            let _ = rings.send(());
            Ok(())
        }))
        .ok()
}

/// Ends what `listen` began.
fn stop_listening(token: Option<i64>) {
    if let Some(token) = token
        && let Ok(listener) = UserNotificationListener::Current()
    {
        let _ = listener.RemoveNotificationChanged(token);
    }
}

impl Drop for NoticeWatch {
    fn drop(&mut self) {
        self.over.store(true, Ordering::Release);
        let _ = self.wake.send(());
        if let Some(thread) = self.thread.take() {
            let deadline = std::time::Instant::now() + Duration::from_secs(1);
            crate::msg_wait::join_answering_messages(thread, deadline);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_line_is_the_title_and_one_with_no_words_is_none() {
        let of = |lines: &[&str]| {
            Notice::of(1, "App".into(), "id".into(), lines.iter().map(|l| l.to_string()).collect())
        };
        let notice = of(&["Ana", "Bora jogar\nhoje?", "", "às 20h"]).unwrap();
        assert_eq!((notice.title.as_str(), notice.body.as_str()), ("Ana", "Bora jogar hoje? · às 20h"));
        assert_eq!(of(&["", "só o corpo"]).unwrap().title, "só o corpo");
        assert!(of(&["", "  "]).is_none() && of(&[]).is_none());
    }
}
