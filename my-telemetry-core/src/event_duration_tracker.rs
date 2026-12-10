use rust_extensions::{date_time::DateTimeAsMicroseconds, StrOrString};

use crate::{my_telemetry_event::TelemetryEventTag, EventNumbers, MyTelemetryContext};

pub struct EventDurationTracker {
    pub my_telemetry: MyTelemetryContext,
    /// Taken of the processes of `my_telemetry` as the tracking started - before the events
    /// which start within it - and written as it is dropped
    pub numbers: EventNumbers,
    pub event_name: Option<StrOrString<'static>>,
    pub started: DateTimeAsMicroseconds,
    pub ok_result: Option<StrOrString<'static>>,
    pub fail_result: Option<String>,
    pub tags: Option<Vec<TelemetryEventTag>>,
    pub ignore_this_event: bool,
}

impl EventDurationTracker {
    pub fn new(
        event_name: impl Into<StrOrString<'static>>,
        ok_result: Option<StrOrString<'static>>,
    ) -> Self {
        let event_name = event_name.into();
        let now = DateTimeAsMicroseconds::now();
        let my_telemetry = MyTelemetryContext::Single(now.unix_microseconds);
        Self {
            numbers: my_telemetry.take_event_numbers(),
            my_telemetry,
            event_name: Some(event_name),
            started: now,
            ok_result,
            fail_result: None,
            tags: None,
            ignore_this_event: false,
        }
    }
    pub fn set_fail_result(&mut self, result: String) {
        self.fail_result = Some(result);
        self.ok_result = None;
    }

    pub fn set_ok_result(&mut self, result: impl Into<StrOrString<'static>>) {
        self.ok_result = Some(result.into());
    }
    pub fn ignore_this_event(&mut self) {
        self.ignore_this_event = true;
    }

    pub fn do_not_ignore_this_event(&mut self) {
        self.ignore_this_event = false;
    }

    pub fn add_tag(
        mut self,
        key: impl Into<StrOrString<'static>>,
        value: impl Into<StrOrString<'static>>,
    ) -> Self {
        if self.tags.is_none() {
            self.tags = Some(Vec::new());
        }

        self.tags.as_mut().unwrap().push(TelemetryEventTag {
            key: key.into().to_string(),
            value: value.into().to_string(),
        });

        self
    }
}

impl Drop for EventDurationTracker {
    fn drop(&mut self) {
        if self.ignore_this_event {
            return;
        }

        if !crate::TELEMETRY_INTERFACE.is_telemetry_set_up() {
            return;
        }

        let Some(event_name) = self.event_name.take() else {
            return;
        };

        let fail = self.fail_result.take();

        let success = if fail.is_some() {
            None
        } else {
            Some(match self.ok_result.take() {
                Some(ok_result) => ok_result.to_string(),
                None => "Duration tracking".to_string(),
            })
        };

        crate::TELEMETRY_INTERFACE.write_event(
            &self.my_telemetry,
            self.started,
            event_name.as_str().to_string(),
            success,
            fail,
            self.tags.take(),
            &self.numbers,
        );
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{atomic::Ordering, Mutex, MutexGuard};

    use super::*;
    use crate::{TelemetryEvent, TELEMETRY_INTERFACE};

    /// A tracker writes into the telemetry of the process: the tests which read it go one
    /// at a time
    static TELEMETRY_OF_THE_PROCESS: Mutex<()> = Mutex::new(());

    fn telemetry_of_the_process() -> MutexGuard<'static, ()> {
        let guard = TELEMETRY_OF_THE_PROCESS
            .lock()
            .unwrap_or_else(|err| err.into_inner());

        TELEMETRY_INTERFACE
            .writer_is_set
            .store(true, Ordering::Relaxed);
        TELEMETRY_INTERFACE
            .telemetry_collector
            .lock()
            .clear_events();

        guard
    }

    fn written() -> Vec<TelemetryEvent> {
        TELEMETRY_INTERFACE
            .telemetry_collector
            .lock()
            .get_events()
            .unwrap_or_default()
    }

    #[test]
    fn a_tracker_started_first_and_dropped_last_gets_the_lowest_number() {
        const PROCESS: i64 = 1_700_000_000_000_301;

        let _telemetry = telemetry_of_the_process();
        let ctx = MyTelemetryContext::Single(PROCESS);

        let parent = ctx.start_event_tracking("parent");
        let child = ctx.start_event_tracking("child");

        TELEMETRY_INTERFACE.write_success(
            &ctx,
            DateTimeAsMicroseconds::now(),
            "leaf".to_string(),
            "ok".to_string(),
            None,
        );

        drop(child);
        drop(parent);

        let written: Vec<_> = written()
            .into_iter()
            .map(|event| (event.process_id, event.no, event.data))
            .collect();

        assert_eq!(
            vec![
                (PROCESS, 3, "leaf".to_string()),
                (PROCESS, 2, "child".to_string()),
                (PROCESS, 1, "parent".to_string()),
            ],
            written
        );
    }

    #[test]
    fn a_tracker_writes_its_result_and_its_tags() {
        const PROCESS: i64 = 1_700_000_000_000_302;

        let _telemetry = telemetry_of_the_process();
        let ctx = MyTelemetryContext::Single(PROCESS);

        let mut tracker = ctx.start_event_tracking("event").add_tag("key", "value");
        tracker.set_fail_result("failed".to_string());
        drop(tracker);

        let written = written();
        assert_eq!(1, written.len());

        let event = &written[0];
        assert_eq!(1, event.no);
        assert_eq!(None, event.success);
        assert_eq!(Some("failed"), event.fail.as_deref());

        let tags: Vec<_> = event
            .tags
            .iter()
            .flatten()
            .map(|tag| (tag.key.as_str(), tag.value.as_str()))
            .collect();
        assert_eq!(vec![("key", "value")], tags);
    }

    #[test]
    fn a_tracker_of_an_empty_context_writes_nothing() {
        let _telemetry = telemetry_of_the_process();

        let tracker = MyTelemetryContext::Empty.start_event_tracking("event");
        assert!(tracker.numbers.is_empty());
        drop(tracker);

        assert!(written().is_empty());
    }

    #[test]
    fn a_new_tracker_numbers_its_new_process_from_1() {
        let mut tracker = MyTelemetryContext::start_duration_tracking("event");
        tracker.ignore_this_event();

        let MyTelemetryContext::Single(process_id) = tracker.my_telemetry else {
            panic!("A new tracker starts a process");
        };

        assert_eq!(1, tracker.numbers.get(process_id));
    }
}
