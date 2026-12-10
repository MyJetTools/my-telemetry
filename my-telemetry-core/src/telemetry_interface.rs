use std::sync::atomic::AtomicBool;

use parking_lot::Mutex;
use rust_extensions::date_time::DateTimeAsMicroseconds;

use crate::{
    my_telemetry_event::TelemetryEventTag, EventNumbers, MyTelemetryContext, TelemetryCollector,
    TelemetryEvent,
};

pub struct TelemetryInterface {
    pub telemetry_collector: Mutex<TelemetryCollector>,
    pub writer_is_set: AtomicBool,
}

impl TelemetryInterface {
    pub fn new() -> Self {
        Self {
            telemetry_collector: Mutex::new(TelemetryCollector::new()),
            writer_is_set: AtomicBool::new(false),
        }
    }

    pub fn is_telemetry_set_up(&self) -> bool {
        self.writer_is_set
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Writes an event which ends now, taking its numbers now - right for an event nothing
    /// of its process starts within. One which other events start within takes its numbers
    /// as it starts: [`Self::write_success_with_numbers`].
    pub fn write_success(
        &self,
        ctx: &MyTelemetryContext,
        started: DateTimeAsMicroseconds,
        data: String,
        success: String,
        tags: Option<Vec<TelemetryEventTag>>,
    ) {
        if !self.is_telemetry_set_up() {
            return;
        }

        let numbers = ctx.take_event_numbers();
        self.write_event(ctx, started, data, Some(success), None, tags, &numbers);
    }

    /// As [`Self::write_success`], the event numbered with what
    /// [`MyTelemetryContext::take_event_numbers`] gave as it started
    pub fn write_success_with_numbers(
        &self,
        ctx: &MyTelemetryContext,
        started: DateTimeAsMicroseconds,
        data: String,
        success: String,
        tags: Option<Vec<TelemetryEventTag>>,
        numbers: EventNumbers,
    ) {
        self.write_event(ctx, started, data, Some(success), None, tags, &numbers);
    }

    /// Writes an event which ends now, taking its numbers now - see [`Self::write_success`]
    pub fn write_fail(
        &self,
        ctx: &MyTelemetryContext,
        started: DateTimeAsMicroseconds,
        data: String,
        fail: String,
        tags: Option<Vec<TelemetryEventTag>>,
    ) {
        if !self.is_telemetry_set_up() {
            return;
        }

        let numbers = ctx.take_event_numbers();
        self.write_event(ctx, started, data, None, Some(fail), tags, &numbers);
    }

    /// As [`Self::write_fail`], the event numbered with what
    /// [`MyTelemetryContext::take_event_numbers`] gave as it started
    pub fn write_fail_with_numbers(
        &self,
        ctx: &MyTelemetryContext,
        started: DateTimeAsMicroseconds,
        data: String,
        fail: String,
        tags: Option<Vec<TelemetryEventTag>>,
        numbers: EventNumbers,
    ) {
        self.write_event(ctx, started, data, None, Some(fail), tags, &numbers);
    }

    /// An event per process of the context, each with the number it took of that process
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn write_event(
        &self,
        ctx: &MyTelemetryContext,
        started: DateTimeAsMicroseconds,
        data: String,
        success: Option<String>,
        fail: Option<String>,
        tags: Option<Vec<TelemetryEventTag>>,
        numbers: &EventNumbers,
    ) {
        if !self.is_telemetry_set_up() {
            return;
        }

        let started = started.unix_microseconds;
        let finished = DateTimeAsMicroseconds::now().unix_microseconds;

        match ctx {
            MyTelemetryContext::Single(process_id) => {
                let event = TelemetryEvent {
                    process_id: *process_id,
                    started,
                    finished,
                    data,
                    success,
                    fail,
                    tags,
                    no: numbers.get(*process_id),
                };

                self.telemetry_collector.lock().write(event)
            }
            MyTelemetryContext::Multiple(ids) => {
                // An empty list names no process: nothing to write, as for `Empty`.
                let Some((last_id, other_ids)) = ids.split_last() else {
                    return;
                };

                let mut events = Vec::with_capacity(ids.len());

                for process_id in other_ids {
                    events.push(TelemetryEvent {
                        process_id: *process_id,
                        started,
                        finished,
                        data: data.clone(),
                        success: success.clone(),
                        fail: fail.clone(),
                        tags: tags.clone(),
                        no: numbers.get(*process_id),
                    });
                }

                // The last one takes what the others were given copies of
                events.push(TelemetryEvent {
                    process_id: *last_id,
                    started,
                    finished,
                    data,
                    success,
                    fail,
                    tags,
                    no: numbers.get(*last_id),
                });

                self.telemetry_collector.lock().write_events(events)
            }
            MyTelemetryContext::Empty => {}
        }
    }

    pub async fn write_telemetry_event(&self, event: TelemetryEvent) {
        let mut write_access = self.telemetry_collector.lock();
        write_access.write(event)
    }

    pub async fn write_telemetry_events(&self, events: Vec<TelemetryEvent>) {
        let mut write_access = self.telemetry_collector.lock();

        for event in events {
            write_access.write(event);
        }
    }
}

pub struct MyTelemetryCompiler {
    items: Vec<i64>,
}

impl MyTelemetryCompiler {
    pub fn new() -> Self {
        Self { items: Vec::new() }
    }

    pub fn add(&mut self, item: &MyTelemetryContext) {
        match item {
            MyTelemetryContext::Single(value) => self.items.push(*value),
            MyTelemetryContext::Multiple(values) => self.items.extend_from_slice(values.as_slice()),
            MyTelemetryContext::Empty => {}
        }
    }

    /// The contexts added so far as one. Nothing added, or only `Empty` ones, gives
    /// `Empty`.
    pub fn compile(self) -> MyTelemetryContext {
        if self.items.is_empty() {
            return MyTelemetryContext::Empty;
        }

        if self.items.len() == 1 {
            return MyTelemetryContext::Single(self.items[0]);
        }

        return MyTelemetryContext::Multiple(self.items);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use rust_extensions::date_time::DateTimeAsMicroseconds;

    use super::*;

    fn interface_with_writer() -> TelemetryInterface {
        let interface = TelemetryInterface::new();
        interface.writer_is_set.store(true, Ordering::Relaxed);
        interface
    }

    fn written_process_ids(interface: &TelemetryInterface) -> Vec<i64> {
        interface
            .telemetry_collector
            .lock()
            .get_events()
            .unwrap_or_default()
            .into_iter()
            .map(|event| event.process_id)
            .collect()
    }

    #[test]
    fn the_compiler_gives_empty_when_nothing_names_a_process() {
        assert!(matches!(
            MyTelemetryCompiler::new().compile(),
            MyTelemetryContext::Empty
        ));

        let mut compiler = MyTelemetryCompiler::new();
        compiler.add(&MyTelemetryContext::Empty);
        assert!(matches!(compiler.compile(), MyTelemetryContext::Empty));
    }

    #[test]
    fn the_compiler_collects_the_ids() {
        let mut compiler = MyTelemetryCompiler::new();
        compiler.add(&MyTelemetryContext::Single(1));
        assert!(matches!(compiler.compile(), MyTelemetryContext::Single(1)));

        let mut compiler = MyTelemetryCompiler::new();
        compiler.add(&MyTelemetryContext::Single(1));
        compiler.add(&MyTelemetryContext::Multiple(vec![2, 3]));
        let ctx = compiler.compile();
        assert!(matches!(&ctx, MyTelemetryContext::Multiple(ids) if ids == &vec![1, 2, 3]));
    }

    #[test]
    fn an_empty_multiple_context_writes_nothing() {
        let interface = interface_with_writer();
        let ctx = MyTelemetryContext::Multiple(vec![]);

        interface.write_success(
            &ctx,
            DateTimeAsMicroseconds::now(),
            "data".to_string(),
            "ok".to_string(),
            None,
        );
        interface.write_fail(
            &ctx,
            DateTimeAsMicroseconds::now(),
            "data".to_string(),
            "failed".to_string(),
            None,
        );

        assert!(written_process_ids(&interface).is_empty());
    }

    #[test]
    fn a_multiple_context_writes_one_event_per_process() {
        let interface = interface_with_writer();
        let ctx = MyTelemetryContext::Multiple(vec![1, 2, 3]);

        interface.write_success(
            &ctx,
            DateTimeAsMicroseconds::now(),
            "data".to_string(),
            "ok".to_string(),
            None,
        );
        assert_eq!(written_process_ids(&interface), vec![1, 2, 3]);

        interface.write_fail(
            &ctx,
            DateTimeAsMicroseconds::now(),
            "data".to_string(),
            "failed".to_string(),
            None,
        );
        assert_eq!(written_process_ids(&interface), vec![1, 2, 3]);
    }

    /// Process id, number, data of each event written
    fn written(interface: &TelemetryInterface) -> Vec<(i64, u64, String)> {
        interface
            .telemetry_collector
            .lock()
            .get_events()
            .unwrap_or_default()
            .into_iter()
            .map(|event| (event.process_id, event.no, event.data))
            .collect()
    }

    fn write_success(interface: &TelemetryInterface, ctx: &MyTelemetryContext, data: &str) {
        let started = DateTimeAsMicroseconds::now();
        interface.write_success(ctx, started, data.to_string(), "ok".to_string(), None);
    }

    #[test]
    fn an_event_written_as_it_ends_takes_its_numbers_then() {
        const PROCESS: i64 = 1_700_000_000_000_201;

        let interface = interface_with_writer();
        let ctx = MyTelemetryContext::Single(PROCESS);

        write_success(&interface, &ctx, "first");
        interface.write_fail(
            &ctx,
            DateTimeAsMicroseconds::now(),
            "second".to_string(),
            "failed".to_string(),
            None,
        );

        assert_eq!(
            vec![
                (PROCESS, 1, "first".to_string()),
                (PROCESS, 2, "second".to_string())
            ],
            written(&interface)
        );
    }

    #[test]
    fn an_event_is_written_with_the_numbers_it_took_as_it_started() {
        const PROCESS: i64 = 1_700_000_000_000_202;

        let interface = interface_with_writer();
        let ctx = MyTelemetryContext::Single(PROCESS);

        let started = DateTimeAsMicroseconds::now();
        let numbers = ctx.take_event_numbers();

        write_success(&interface, &ctx, "child");

        interface.write_success_with_numbers(
            &ctx,
            started,
            "parent".to_string(),
            "ok".to_string(),
            None,
            numbers,
        );

        assert_eq!(
            vec![
                (PROCESS, 2, "child".to_string()),
                (PROCESS, 1, "parent".to_string())
            ],
            written(&interface)
        );
    }

    #[test]
    fn a_multiple_context_writes_each_process_its_number() {
        const ONE: i64 = 1_700_000_000_000_203;
        const OTHER: i64 = 1_700_000_000_000_204;

        let interface = interface_with_writer();

        // ONE has numbered two events of its own
        let one = MyTelemetryContext::Single(ONE);
        one.take_event_numbers();
        one.take_event_numbers();

        let ctx = MyTelemetryContext::Multiple(vec![ONE, OTHER]);
        let numbers = ctx.take_event_numbers();

        interface.write_fail_with_numbers(
            &ctx,
            DateTimeAsMicroseconds::now(),
            "data".to_string(),
            "failed".to_string(),
            None,
            numbers,
        );

        assert_eq!(
            vec![(ONE, 3, "data".to_string()), (OTHER, 1, "data".to_string())],
            written(&interface)
        );

        write_success(&interface, &ctx, "leaf");

        assert_eq!(
            vec![(ONE, 4, "leaf".to_string()), (OTHER, 2, "leaf".to_string())],
            written(&interface)
        );
    }

    #[test]
    fn an_empty_context_writes_nothing() {
        let interface = interface_with_writer();
        let ctx = MyTelemetryContext::Empty;

        write_success(&interface, &ctx, "data");

        interface.write_success_with_numbers(
            &ctx,
            DateTimeAsMicroseconds::now(),
            "data".to_string(),
            "ok".to_string(),
            None,
            ctx.take_event_numbers(),
        );

        interface.write_fail_with_numbers(
            &ctx,
            DateTimeAsMicroseconds::now(),
            "data".to_string(),
            "failed".to_string(),
            None,
            ctx.take_event_numbers(),
        );

        assert!(written(&interface).is_empty());
    }

    #[test]
    fn no_number_is_taken_while_telemetry_is_not_written() {
        const PROCESS: i64 = 1_700_000_000_000_205;

        let interface = TelemetryInterface::new();
        let ctx = MyTelemetryContext::Single(PROCESS);

        write_success(&interface, &ctx, "data");

        assert!(written(&interface).is_empty());
        assert_eq!(1, ctx.take_event_numbers().get(PROCESS));
    }
}
