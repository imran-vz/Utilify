//! Notification Center, through `rune-notify`. Posting needs the bundled
//! app (a bare executable has no bundle id); without it these do nothing.

/// A notification to post. One with the same `tag` replaces the earlier.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub tag: String,
    pub title: String,
    pub body: String,
    pub actions: Vec<NoticeAction>,
}

/// A button on a notification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoticeAction {
    pub id: String,
    pub label: String,
}

pub fn post(notice: &Notice) {
    if !rune_notify::available() {
        log::info!("Not bundled, so not notifying: {}", notice.title);
        return;
    }
    let mut n = rune_notify::Notification::new(notice.tag.as_str(), notice.title.as_str())
        .body(notice.body.as_str())
        .sound(true);
    for a in &notice.actions {
        n = n.action(a.id.as_str(), a.label.as_str());
    }
    if !rune_notify::post(&n) {
        log::warn!("Posting the notification \"{}\" failed", notice.title);
    }
}

/// Take a posted notification back.
pub fn retract(tag: &str) {
    if rune_notify::available() {
        rune_notify::remove(&[tag]);
    }
}

/// `f(tag, action)` when a notification or one of its buttons is clicked
/// (`action` is `None` for the notification itself). Runs on any thread.
pub fn on_click(f: impl Fn(&str, Option<&str>) + Send + Sync + 'static) {
    if rune_notify::available() {
        rune_notify::on_click(move |click| f(&click.id, click.action()));
    }
}
