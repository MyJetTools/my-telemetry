//! The numbers of the events of a process.
//!
//! A process goes through several services, and their clocks differ: the microseconds an
//! event started at order the events of a process only within one service. A number
//! orders them all. Each process has a counter, numbers start at 1, and an event takes the
//! next number of each process of its context as it starts - it is written when it ends,
//! but a parent must come before its children.
//!
//! The process carries the last number taken from service to service and back - the
//! [`PROCESS_NO_HEADER`] header or metadata: the caller sends its last numbers, the callee
//! moves its counters on to them before its request event takes a number and answers with
//! its last numbers, and the caller moves on to those. Counters only move forward: a number
//! not above the counter is ignored.
//!
//! The counters are kept by process id, not in [`MyTelemetryContext`]: clones of a context
//! share one counter, and the context keeps its shape. A counter untouched for
//! [`FORGET_AFTER`] is forgotten.

use std::{
    fmt::Write,
    time::{Duration, Instant},
};

use ahash::AHashMap;
use parking_lot::Mutex;

use crate::MyTelemetryContext;

/// The header - gRPC metadata - which carries the last numbers of the processes of a
/// request: `<process id>:<last number>` pairs joined by `,`. The ids are in it because the
/// code which reads the response of a gRPC call has no context.
pub const PROCESS_NO_HEADER: &str = "process-no";

/// A counter untouched this long is forgotten: its process is over
const FORGET_AFTER: Duration = Duration::from_secs(60);

/// The counters are looked through for the ones to forget at most this often
const SWEEP_EVERY: Duration = Duration::from_secs(5);

lazy_static::lazy_static! {
    static ref PROCESS_COUNTERS: Mutex<ProcessCounters> =
        Mutex::new(ProcessCounters::new(Instant::now()));
}

/// The numbers one event took: one per process of its context.
/// [`MyTelemetryContext::take_event_numbers`] takes them as the event starts; the event,
/// written, carries the number of each of its processes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EventNumbers {
    /// Process id, number
    numbers: Vec<(i64, u64)>,
}

impl EventNumbers {
    /// The number the event took of the process. 0 - none: the event is not numbered.
    pub fn get(&self, process_id: i64) -> u64 {
        self.numbers
            .iter()
            .find(|(id, _)| *id == process_id)
            .map(|(_, no)| *no)
            .unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.numbers.is_empty()
    }
}

pub(crate) fn take_event_numbers(ctx: &MyTelemetryContext) -> EventNumbers {
    if names_no_process(ctx) {
        return EventNumbers::default();
    }

    PROCESS_COUNTERS
        .lock()
        .take_event_numbers(ctx, Instant::now())
}

pub(crate) fn get_process_no_header(ctx: &MyTelemetryContext) -> Option<String> {
    if names_no_process(ctx) {
        return None;
    }

    PROCESS_COUNTERS
        .lock()
        .get_process_no_header(ctx, Instant::now())
}

pub(crate) fn go_on_from_process_no_header(value: &str) {
    PROCESS_COUNTERS
        .lock()
        .go_on_from_process_no_header(value, Instant::now());
}

/// Nothing to count - the registry is not locked for it
fn names_no_process(ctx: &MyTelemetryContext) -> bool {
    match ctx {
        MyTelemetryContext::Empty => true,
        MyTelemetryContext::Single(_) => false,
        MyTelemetryContext::Multiple(ids) => ids.is_empty(),
    }
}

/// The process ids of a context, each once: a context merged from contexts of one process
/// names it more than once, and an event takes one number of it
fn process_ids(ctx: &MyTelemetryContext) -> impl Iterator<Item = i64> + '_ {
    let ids: &[i64] = match ctx {
        MyTelemetryContext::Empty => &[],
        MyTelemetryContext::Single(id) => std::slice::from_ref(id),
        MyTelemetryContext::Multiple(ids) => ids.as_slice(),
    };

    ids.iter()
        .enumerate()
        .filter(|(index, id)| !ids[..*index].contains(id))
        .map(|(_, id)| *id)
}

/// The pairs of a [`PROCESS_NO_HEADER`] value; a broken one is skipped
fn parse_process_no_header(value: &str) -> impl Iterator<Item = (i64, u64)> + '_ {
    value.split(',').filter_map(|pair| {
        let (process_id, no) = pair.split_once(':')?;
        Some((process_id.trim().parse().ok()?, no.trim().parse().ok()?))
    })
}

struct Counter {
    /// The last number taken - or met in a header
    last: u64,
    touched: Instant,
}

/// The counters of the processes this service has seen. `now` is given to every call,
/// so that the tests can tell the time.
pub(crate) struct ProcessCounters {
    counters: AHashMap<i64, Counter>,
    swept: Instant,
}

impl ProcessCounters {
    pub fn new(now: Instant) -> Self {
        Self {
            counters: AHashMap::new(),
            swept: now,
        }
    }

    pub fn take_event_numbers(&mut self, ctx: &MyTelemetryContext, now: Instant) -> EventNumbers {
        self.sweep_if_due(now);

        let numbers = process_ids(ctx)
            .map(|process_id| {
                let counter = self.counters.entry(process_id).or_insert(Counter {
                    last: 0,
                    touched: now,
                });

                counter.last += 1;
                counter.touched = now;

                (process_id, counter.last)
            })
            .collect();

        EventNumbers { numbers }
    }

    pub fn get_process_no_header(
        &mut self,
        ctx: &MyTelemetryContext,
        now: Instant,
    ) -> Option<String> {
        self.sweep_if_due(now);

        let mut result = String::new();

        for process_id in process_ids(ctx) {
            let Some(counter) = self.counters.get_mut(&process_id) else {
                continue;
            };

            counter.touched = now;

            if !result.is_empty() {
                result.push(',');
            }

            write!(result, "{}:{}", process_id, counter.last).unwrap();
        }

        if result.is_empty() {
            return None;
        }

        Some(result)
    }

    pub fn go_on_from_process_no_header(&mut self, value: &str, now: Instant) {
        self.sweep_if_due(now);

        for (process_id, no) in parse_process_no_header(value) {
            // 0 is no number: nothing to move on to
            if no == 0 {
                continue;
            }

            let counter = self.counters.entry(process_id).or_insert(Counter {
                last: 0,
                touched: now,
            });

            counter.last = counter.last.max(no);
            counter.touched = now;
        }
    }

    fn sweep_if_due(&mut self, now: Instant) {
        if now.saturating_duration_since(self.swept) < SWEEP_EVERY {
            return;
        }

        self.swept = now;

        self.counters
            .retain(|_, counter| now.saturating_duration_since(counter.touched) < FORGET_AFTER);
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.counters.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROCESS: i64 = 1_700_000_000_000_001;
    const OTHER_PROCESS: i64 = 1_700_000_000_000_002;

    fn single() -> MyTelemetryContext {
        MyTelemetryContext::Single(PROCESS)
    }

    fn take(counters: &mut ProcessCounters, ctx: &MyTelemetryContext, now: Instant) -> u64 {
        counters.take_event_numbers(ctx, now).get(PROCESS)
    }

    #[test]
    fn numbers_start_at_1_and_go_on_per_process() {
        let now = Instant::now();
        let mut counters = ProcessCounters::new(now);

        assert_eq!(1, take(&mut counters, &single(), now));
        assert_eq!(2, take(&mut counters, &single(), now));

        let other = MyTelemetryContext::Single(OTHER_PROCESS);
        assert_eq!(
            1,
            counters.take_event_numbers(&other, now).get(OTHER_PROCESS)
        );

        assert_eq!(3, take(&mut counters, &single(), now));
    }

    #[test]
    fn the_header_carries_the_last_numbers_there_and_back() {
        let now = Instant::now();
        let mut caller = ProcessCounters::new(now);
        let mut callee = ProcessCounters::new(now);

        assert_eq!(None, caller.get_process_no_header(&single(), now));

        // The caller: its own events, then the request
        take(&mut caller, &single(), now);
        take(&mut caller, &single(), now);
        let request_header = caller.get_process_no_header(&single(), now).unwrap();
        assert_eq!(format!("{}:2", PROCESS), request_header);

        // The callee moves on before its request event takes a number
        callee.go_on_from_process_no_header(&request_header, now);
        assert_eq!(3, take(&mut callee, &single(), now));
        assert_eq!(4, take(&mut callee, &single(), now));
        let response_header = callee.get_process_no_header(&single(), now).unwrap();
        assert_eq!(format!("{}:4", PROCESS), response_header);

        // The caller moves on to what the callee answers
        caller.go_on_from_process_no_header(&response_header, now);
        assert_eq!(5, take(&mut caller, &single(), now));
    }

    #[test]
    fn counters_never_go_back() {
        let now = Instant::now();
        let mut counters = ProcessCounters::new(now);

        for _ in 0..5 {
            take(&mut counters, &single(), now);
        }

        counters.go_on_from_process_no_header(&format!("{}:3", PROCESS), now);
        counters.go_on_from_process_no_header(&format!("{}:5", PROCESS), now);
        counters.go_on_from_process_no_header(&format!("{}:0", PROCESS), now);
        assert_eq!(6, take(&mut counters, &single(), now));

        counters.go_on_from_process_no_header(&format!("{}:10", PROCESS), now);
        assert_eq!(11, take(&mut counters, &single(), now));
    }

    #[test]
    fn broken_pairs_are_skipped() {
        let now = Instant::now();
        let mut counters = ProcessCounters::new(now);

        // Spaces around the pairs - a proxy which joins two headers into one puts them
        counters.go_on_from_process_no_header(
            &format!(
                "abc:1,{p}:,:3,{p},{p}:-1,{p}:1:2,{p}:x,, {p} : 7 ,{o}:0",
                p = PROCESS,
                o = OTHER_PROCESS
            ),
            now,
        );

        assert_eq!(8, take(&mut counters, &single(), now));

        // 0 is no number: no counter for it
        let other = MyTelemetryContext::Single(OTHER_PROCESS);
        assert_eq!(None, counters.get_process_no_header(&other, now));

        counters.go_on_from_process_no_header("", now);
        counters.go_on_from_process_no_header("not a header", now);
        assert_eq!(1, counters.len());
    }

    #[test]
    fn a_multiple_context_takes_a_number_of_each_process() {
        let now = Instant::now();
        let mut counters = ProcessCounters::new(now);

        for _ in 0..4 {
            take(&mut counters, &single(), now);
        }

        // Named twice - one number
        let ctx = MyTelemetryContext::Multiple(vec![PROCESS, OTHER_PROCESS, PROCESS]);

        let numbers = counters.take_event_numbers(&ctx, now);
        assert_eq!(5, numbers.get(PROCESS));
        assert_eq!(1, numbers.get(OTHER_PROCESS));
        assert_eq!(0, numbers.get(12345));

        assert_eq!(
            Some(format!("{}:5,{}:1", PROCESS, OTHER_PROCESS)),
            counters.get_process_no_header(&ctx, now)
        );

        counters.go_on_from_process_no_header(&format!("{}:9,{}:2", OTHER_PROCESS, PROCESS), now);

        let numbers = counters.take_event_numbers(&ctx, now);
        assert_eq!(6, numbers.get(PROCESS));
        assert_eq!(10, numbers.get(OTHER_PROCESS));
    }

    #[test]
    fn an_empty_context_takes_nothing() {
        let now = Instant::now();
        let mut counters = ProcessCounters::new(now);

        for ctx in [
            MyTelemetryContext::Empty,
            MyTelemetryContext::Multiple(vec![]),
        ] {
            assert!(counters.take_event_numbers(&ctx, now).is_empty());
            assert_eq!(None, counters.get_process_no_header(&ctx, now));

            assert!(take_event_numbers(&ctx).is_empty());
            assert_eq!(None, get_process_no_header(&ctx));
        }

        assert_eq!(0, counters.len());
    }

    #[test]
    fn a_counter_untouched_for_a_minute_is_forgotten() {
        let started = Instant::now();
        let at = |seconds| started + Duration::from_secs(seconds);

        let mut counters = ProcessCounters::new(started);
        let other = MyTelemetryContext::Single(OTHER_PROCESS);

        take(&mut counters, &single(), at(0));
        take(&mut counters, &single(), at(0));
        counters.take_event_numbers(&other, at(0));

        // Reading the header touches the counter too: OTHER_PROCESS is touched from here
        // on, PROCESS is not. A sweep at 58 - PROCESS is not a minute old yet.
        counters.get_process_no_header(&other, at(30));
        counters.get_process_no_header(&other, at(58));
        assert_eq!(2, counters.len());

        // The sweep is at most every few seconds: PROCESS has been untouched for over a
        // minute, but the last sweep was 3 seconds ago
        counters.get_process_no_header(&other, at(61));
        assert_eq!(2, counters.len());

        counters.get_process_no_header(&other, at(64));
        assert_eq!(1, counters.len());
        assert_eq!(
            None,
            counters.get_process_no_header(&single(), at(64)),
            "Untouched since 0 - forgotten"
        );
        assert_eq!(
            Some(format!("{}:1", OTHER_PROCESS)),
            counters.get_process_no_header(&other, at(64))
        );

        // A process forgotten starts over
        assert_eq!(1, take(&mut counters, &single(), at(64)));
    }

    #[test]
    fn the_registry_is_shared_by_the_clones_of_a_context() {
        let ctx = MyTelemetryContext::Single(PROCESS + 100);
        let clone = ctx.clone();

        assert_eq!(None, ctx.get_process_no_header());
        assert_eq!(1, ctx.take_event_numbers().get(PROCESS + 100));
        assert_eq!(2, clone.take_event_numbers().get(PROCESS + 100));

        MyTelemetryContext::go_on_from_process_no_header(&format!("{}:7", PROCESS + 100));
        assert_eq!(
            Some(format!("{}:7", PROCESS + 100)),
            clone.get_process_no_header()
        );
        assert_eq!(8, ctx.take_event_numbers().get(PROCESS + 100));
    }
}
