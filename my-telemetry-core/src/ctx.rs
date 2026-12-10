use rust_extensions::{date_time::DateTimeAsMicroseconds, StrOrString};

use crate::{EventDurationTracker, EventNumbers};

#[derive(Debug, Clone)]
pub enum MyTelemetryContext {
    Empty,
    Single(i64),
    Multiple(Vec<i64>),
}

impl MyTelemetryContext {
    pub fn create_empty() -> Self {
        Self::Empty
    }

    #[deprecated(note = "Use MyTelemetryContext::start_duration_tracking('my-process-name')")]
    pub fn new() -> Self {
        Self::Single(DateTimeAsMicroseconds::now().unix_microseconds)
    }

    #[deprecated(note = "Use MyTelemetryContext::start_duration_tracking('my-process-name')")]
    pub fn track_timer_duration(
        process_name: impl Into<StrOrString<'static>>,
    ) -> EventDurationTracker {
        EventDurationTracker::new(process_name, None)
    }

    pub fn start_duration_tracking(
        process_name: impl Into<StrOrString<'static>>,
    ) -> EventDurationTracker {
        EventDurationTracker::new(process_name, None)
    }

    pub fn start_event_tracking(
        &self,
        event_name: impl Into<StrOrString<'static>>,
    ) -> EventDurationTracker {
        EventDurationTracker {
            my_telemetry: self.clone(),
            numbers: self.take_event_numbers(),
            event_name: Some(event_name.into()),
            started: DateTimeAsMicroseconds::now(),
            ok_result: None,
            fail_result: None,
            tags: None,
            ignore_this_event: false,
        }
    }

    /// Merges the contexts into one. No contexts at all give `Empty`.
    pub fn compile<'s, TIter: Iterator<Item = &'s MyTelemetryContext>>(items: TIter) -> Self {
        // Merging into `Empty` takes the first context as it is, and the rest are
        // merged into it from there.
        let mut result = MyTelemetryContext::Empty;

        for item in items {
            result.merge_process(item);
        }

        result
    }

    pub fn restore(process_id: i64) -> Self {
        Self::Single(process_id)
    }

    /// Takes the next number of each process of the context: the numbers of an event which
    /// starts now, to be written with it when it ends - see
    /// [`crate::TelemetryInterface::write_success_with_numbers`]. Take them as the event
    /// starts, not as it ends: a parent must come before its children.
    pub fn take_event_numbers(&self) -> EventNumbers {
        crate::process_numbers::take_event_numbers(self)
    }

    /// The value of the [`crate::PROCESS_NO_HEADER`] header to send with a request - or to
    /// answer one with: the last number taken of each process of the context. `None` - for
    /// `Empty`, or nothing taken yet.
    pub fn get_process_no_header(&self) -> Option<String> {
        crate::process_numbers::get_process_no_header(self)
    }

    /// Moves the counters of the processes on to the numbers of a
    /// [`crate::PROCESS_NO_HEADER`] value: what a request comes with - before its event
    /// takes a number - or what the response to one does. A number not above its counter,
    /// and a pair which does not read, is skipped.
    pub fn go_on_from_process_no_header(value: &str) {
        crate::process_numbers::go_on_from_process_no_header(value)
    }

    pub fn merge_process(&mut self, other: &MyTelemetryContext) {
        match self {
            MyTelemetryContext::Single(id) => {
                let mut new_ids = Vec::new();
                new_ids.push(*id);
                match other {
                    MyTelemetryContext::Single(other_id) => {
                        new_ids.push(*other_id);
                    }
                    MyTelemetryContext::Multiple(other_ids) => {
                        new_ids.extend_from_slice(other_ids);
                    }
                    MyTelemetryContext::Empty => {}
                }
                *self = MyTelemetryContext::Multiple(new_ids);
            }
            MyTelemetryContext::Multiple(ids) => match other {
                MyTelemetryContext::Single(other_id) => {
                    ids.push(*other_id);
                }
                MyTelemetryContext::Multiple(other_ids) => {
                    ids.extend_from_slice(other_ids);
                }
                MyTelemetryContext::Empty => {}
            },
            MyTelemetryContext::Empty => {
                *self = other.clone();
            }
        }
    }

    pub fn parse_from_string(str: &str) -> Result<Self, String> {
        let index = str.find(',');
        if index.is_none() {
            match str.parse::<i64>() {
                Ok(result) => {
                    return Ok(Self::Single(result));
                }
                Err(err) => return Err(format!("{}", err)),
            }
        }

        let mut ids = Vec::new();
        for id in str.split(',') {
            match id.parse::<i64>() {
                Ok(result) => {
                    ids.push(result);
                }
                Err(err) => return Err(format!("{}", err)),
            }
        }
        Ok(Self::Multiple(ids))
    }

    pub fn as_string(&self) -> String {
        match self {
            MyTelemetryContext::Single(value) => value.to_string(),
            MyTelemetryContext::Multiple(values) => {
                let mut result = String::new();
                for (no, value) in values.into_iter().enumerate() {
                    if no > 0 {
                        result.push(',');
                    }
                    result.push_str(&value.to_string());
                }

                result
            }
            MyTelemetryContext::Empty => {
                DateTimeAsMicroseconds::now().unix_microseconds.to_string()
            }
        }
    }
}

impl<'s> IntoIterator for &'s MyTelemetryContext {
    type Item = i64;

    type IntoIter = TelemetryContextIterator<'s>;

    fn into_iter(self) -> Self::IntoIter {
        Self::IntoIter { ctx: self, pos: 0 }
    }
}

pub struct TelemetryContextIterator<'s> {
    ctx: &'s MyTelemetryContext,
    pos: usize,
}

impl<'s> Iterator for TelemetryContextIterator<'s> {
    type Item = i64;

    fn next(&mut self) -> Option<Self::Item> {
        match self.ctx {
            MyTelemetryContext::Single(id) => {
                if self.pos > 0 {
                    return None;
                }
                let result = *id;
                self.pos += 1;
                return Some(result);
            }
            MyTelemetryContext::Multiple(ids) => {
                let result = *ids.get(self.pos)?;
                self.pos += 1;
                return Some(result);
            }
            MyTelemetryContext::Empty => None,
        }
    }
}

impl Into<MyTelemetryContext> for Option<&MyTelemetryContext> {
    fn into(self) -> MyTelemetryContext {
        if let Some(ctx) = self {
            ctx.clone()
        } else {
            MyTelemetryContext::Single(DateTimeAsMicroseconds::now().unix_microseconds).into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iterating_a_multiple_context_gives_every_id_once() {
        let ctx = MyTelemetryContext::Multiple(vec![1, 2, 3]);
        assert_eq!((&ctx).into_iter().collect::<Vec<_>>(), vec![1, 2, 3]);
    }

    #[test]
    fn compiling_no_contexts_gives_empty() {
        let ctx = MyTelemetryContext::compile(std::iter::empty());
        assert!(matches!(ctx, MyTelemetryContext::Empty));
    }

    #[test]
    fn compiling_contexts_merges_their_ids() {
        let one = [MyTelemetryContext::Single(1)];
        assert!(matches!(
            MyTelemetryContext::compile(one.iter()),
            MyTelemetryContext::Single(1)
        ));

        let several = [
            MyTelemetryContext::Single(1),
            MyTelemetryContext::Empty,
            MyTelemetryContext::Multiple(vec![2, 3]),
        ];
        let ctx = MyTelemetryContext::compile(several.iter());
        assert_eq!((&ctx).into_iter().collect::<Vec<_>>(), vec![1, 2, 3]);
    }

    #[test]
    fn iterating_single_and_empty_contexts() {
        assert_eq!(
            (&MyTelemetryContext::Single(7)).into_iter().collect::<Vec<_>>(),
            vec![7]
        );
        assert!((&MyTelemetryContext::Empty).into_iter().next().is_none());
        assert!((&MyTelemetryContext::Multiple(vec![]))
            .into_iter()
            .next()
            .is_none());
    }
}
