//! Forwards new-mail core events to IPC subscribers as JSON lines.

use std::sync::Arc;

use mailx_core::events::{CoreEvent, EventSink, NewMail};
use tokio::sync::broadcast;

/// One JSON line per event, shared by the core sink and every connection task.
pub type EventSender = broadcast::Sender<String>;

pub struct EngineEventSink {
    tx: EventSender,
}

impl EngineEventSink {
    pub fn new(tx: EventSender) -> Self {
        Self { tx }
    }

    fn publish(&self, event: &str, data: serde_json::Value) {
        let frame = serde_json::json!({ "event": event, "data": data });
        if let Ok(line) = serde_json::to_string(&frame) {
            // No subscribers is not an error: events are hints, never state.
            let _ = self.tx.send(format!("{line}\n"));
        }
    }
}

impl EventSink for EngineEventSink {
    fn emit(&self, event: &CoreEvent) {
        if let CoreEvent::NewMail(mail) = event
            && let Ok(data) = serde_json::to_value(mail)
        {
            self.publish("mailx://new-mail", data);
        }
    }

    fn on_inbox_arrivals(&self, mail: &NewMail) {
        if let Ok(data) = serde_json::to_value(mail) {
            self.publish("mailx://inbox-arrivals", data);
        }
    }
}

/// The core keeps its own `Arc<dyn EventSink>`; this helper builds one.
pub fn event_sink(tx: EventSender) -> mailx_core::Events {
    Arc::new(EngineEventSink::new(tx))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> NewMail {
        NewMail {
            account_id: "account-1".into(),
            account_name: "Agent Inbox".into(),
            count: 1,
            messages: Vec::new(),
        }
    }

    #[test]
    fn new_mail_and_arrivals_are_published_as_json_lines() {
        let (tx, mut rx) = broadcast::channel(8);
        let sink = EngineEventSink::new(tx);
        sink.emit(&CoreEvent::NewMail(sample()));
        sink.on_inbox_arrivals(&sample());
        let first: serde_json::Value = serde_json::from_str(rx.try_recv().unwrap().trim()).unwrap();
        assert_eq!(first["event"], "mailx://new-mail");
        assert_eq!(first["data"]["accountId"], "account-1");
        let second: serde_json::Value =
            serde_json::from_str(rx.try_recv().unwrap().trim()).unwrap();
        assert_eq!(second["event"], "mailx://inbox-arrivals");
        assert_eq!(second["data"]["count"], 1);
    }

    #[test]
    fn unrelated_core_events_are_dropped() {
        let (tx, mut rx) = broadcast::channel(8);
        let sink = EngineEventSink::new(tx);
        sink.emit(&CoreEvent::MailStateChanged(mailx_core::MailStateChanged {
            account_ids: vec!["a".into()],
            email_ids: Vec::new(),
            source: mailx_core::MailChangeSource::User,
            kind: mailx_core::MailStateChangeKind::Flags,
            changed_count: 1,
            undo_token: None,
        }));
        assert!(rx.try_recv().is_err());
    }
}
