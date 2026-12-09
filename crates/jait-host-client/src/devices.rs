//! JRST-856: the Paired devices list for Settings. The Host owns the list
//! (`Call::ListDevices`, local-only); the app asks once when the link comes
//! up and again when the Host says it changed (`Event::DevicesChanged`). No
//! timer, never more than one question in flight.
use jait_proto::control::{DeviceInfo, DevicesResult, Outcome, Response};

#[derive(Debug, Default)]
pub struct Devices {
    /// Last answer; `None` until the Host has answered on this run.
    list: Option<Vec<DeviceInfo>>,
    /// The list may be out of date: ask when the link is up.
    stale: bool,
    in_flight: bool,
}

impl Devices {
    /// The list as last answered (`None` = not known yet).
    pub fn list(&self) -> Option<&[DeviceInfo]> {
        self.list.as_deref()
    }

    /// The link came up or the Host reported a change: ask again.
    pub fn mark_stale(&mut self) {
        self.stale = true;
    }

    /// The link dropped: a pending question is gone; ask again on reconnect.
    pub fn link_lost(&mut self) {
        self.in_flight = false;
        self.stale = true;
    }

    /// True when a `ListDevices` should go out now (the caller sends it).
    pub fn wanted(&mut self, up: bool) -> bool {
        if !up || !self.stale || self.in_flight {
            return false;
        }
        self.stale = false;
        self.in_flight = true;
        true
    }

    /// The question could not be sent.
    pub fn unsent(&mut self) {
        self.in_flight = false;
        self.stale = true;
    }

    /// The Host's answer. True when the list changed.
    pub fn answered(&mut self, response: &Response) -> bool {
        self.in_flight = false;
        let Outcome::Ok(_) = &response.outcome else {
            return false;
        };
        let Some(r) = response.clone().result_as::<DevicesResult>() else {
            return false;
        };
        let changed = self.list.as_deref() != Some(r.devices.as_slice());
        self.list = Some(r.devices);
        changed
    }
}

/// "Paired Dec 7, 2026" date part (UTC; the day is all that matters).
pub fn paired_label(paired_at: i64) -> String {
    match chrono::DateTime::from_timestamp(paired_at, 0) {
        Some(t) => t.format("%b %-d, %Y").to_string(),
        None => "unknown".to_string(),
    }
}

/// When the device last connected, relative to `now` (Unix seconds).
pub fn last_seen_label(now: i64, last_seen: Option<i64>) -> String {
    let Some(at) = last_seen else {
        return "never".to_string();
    };
    let s = (now - at).max(0);
    match s {
        0..=59 => "just now".to_string(),
        60..=3599 => format!("{}m ago", s / 60),
        3600..=86_399 => format!("{}h ago", s / 3600),
        _ => format!("{}d ago", s / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(id: &str) -> DeviceInfo {
        DeviceInfo { id: id.into(), name: id.into(), login: "a@b".into(), paired_at: 0, last_seen: None }
    }

    #[test]
    fn asks_once_when_up_and_stale() {
        let mut d = Devices::default();
        assert!(!d.wanted(true), "nothing stale yet");
        d.mark_stale();
        assert!(!d.wanted(false), "link down");
        assert!(d.wanted(true));
        assert!(!d.wanted(true), "one in flight");
    }

    #[test]
    fn a_change_while_in_flight_asks_again_after_the_answer() {
        let mut d = Devices::default();
        d.mark_stale();
        assert!(d.wanted(true));
        d.mark_stale();
        assert!(!d.wanted(true));
        assert!(d.answered(&Response::ok(1, &DevicesResult { devices: vec![dev("a")] })));
        assert!(d.wanted(true));
    }

    #[test]
    fn answer_replaces_the_list_and_reports_change() {
        let mut d = Devices::default();
        assert!(d.list().is_none());
        d.mark_stale();
        d.wanted(true);
        assert!(d.answered(&Response::ok(1, &DevicesResult { devices: vec![] })));
        assert_eq!(d.list(), Some(&[][..]));
        d.mark_stale();
        d.wanted(true);
        assert!(!d.answered(&Response::ok(2, &DevicesResult { devices: vec![] })));
    }

    #[test]
    fn an_error_keeps_the_old_list() {
        let mut d = Devices::default();
        d.mark_stale();
        d.wanted(true);
        d.answered(&Response::ok(1, &DevicesResult { devices: vec![dev("a")] }));
        d.mark_stale();
        d.wanted(true);
        let err = Response::err(2, jait_proto::control::ErrorCode::Internal, "x");
        assert!(!d.answered(&err));
        assert_eq!(d.list().map(|l| l.len()), Some(1));
    }

    #[test]
    fn link_loss_asks_again_on_reconnect() {
        let mut d = Devices::default();
        d.mark_stale();
        assert!(d.wanted(true));
        d.link_lost();
        assert!(d.wanted(true));
    }

    #[test]
    fn labels() {
        assert_eq!(paired_label(1_796_601_600), "Dec 7, 2026");
        assert_eq!(last_seen_label(1000, None), "never");
        assert_eq!(last_seen_label(1000, Some(990)), "just now");
        assert_eq!(last_seen_label(1000, Some(1000 - 300)), "5m ago");
        assert_eq!(last_seen_label(100_000, Some(100_000 - 7200)), "2h ago");
        assert_eq!(last_seen_label(1_000_000, Some(1_000_000 - 3 * 86_400)), "3d ago");
        assert_eq!(last_seen_label(10, Some(50)), "just now");
    }
}
