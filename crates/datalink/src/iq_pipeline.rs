//! Shared channelized sample processing with explicit live/file clock semantics.

use acars::demod::resample::ResampleAdapter;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy)]
pub(crate) enum EventClock {
    /// Host wall clock when the demodulator emits a frame, not RF/GNSS time.
    System,
    /// Existing file/replay clock; distinct from an observed live system time.
    Samples(SystemTime),
}

impl From<SystemTime> for EventClock {
    fn from(start: SystemTime) -> Self {
        Self::Samples(start)
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct FrameContext {
    pub channel_index: usize,
    pub sample_index: u64,
    /// Diagnostic sample duration; never used as the live event wall clock.
    pub seconds_into_recording: f64,
    pub timestamp_unix: f64,
    pub time_source: &'static str,
}

pub(crate) struct IqPipeline<'a, D> {
    adapter: &'a mut ResampleAdapter,
    demods: &'a mut [D],
    sample_index: &'a mut u64,
    sample_rate: u32,
    clock: EventClock,
}

impl<'a, D> IqPipeline<'a, D> {
    pub(crate) fn new(
        adapter: &'a mut ResampleAdapter,
        demods: &'a mut [D],
        sample_index: &'a mut u64,
        sample_rate: u32,
        clock: impl Into<EventClock>,
    ) -> Self {
        Self {
            adapter,
            demods,
            sample_index,
            sample_rate,
            clock: clock.into(),
        }
    }
}

pub(crate) fn collect_iq_frames<D, Frame, Frames, Process>(
    pipeline: &mut IqPipeline<'_, D>,
    re: f32,
    im: f32,
    mut process: Process,
) -> anyhow::Result<Vec<(FrameContext, Frame)>>
where
    Process: FnMut(&mut D, f32, f32) -> anyhow::Result<Frames>,
    Frames: IntoIterator<Item = Frame>,
{
    let mut out = Vec::new();
    for sample in pipeline.adapter.feed(re, im) {
        *pipeline.sample_index = pipeline.sample_index.saturating_add(1);
        let seconds_into_recording = *pipeline.sample_index as f64 / pipeline.sample_rate as f64;
        for (channel_index, demod) in pipeline.demods.iter_mut().enumerate() {
            for frame in process(demod, sample.re, sample.im)? {
                // Read the system clock only for an emitted frame, not for each
                // input sample. No nominal rate, offset or run start contributes
                // to a live timestamp, even if samples are lost or queued.
                let (time, time_source) = match pipeline.clock {
                    EventClock::System => (SystemTime::now(), "system"),
                    EventClock::Samples(start) => (
                        start + Duration::from_secs_f64(seconds_into_recording),
                        "run_start_samples",
                    ),
                };
                let timestamp_unix = time
                    .duration_since(UNIX_EPOCH)
                    .map(|v| v.as_secs_f64())
                    .unwrap_or_default();
                out.push((
                    FrameContext {
                        channel_index,
                        sample_index: *pipeline.sample_index,
                        seconds_into_recording,
                        timestamp_unix,
                        time_source,
                    },
                    frame,
                ));
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn emit(clock: EventClock, rate: u32, index: u64) -> FrameContext {
        let mut adapter = ResampleAdapter::new(None);
        let mut demods = [()];
        let mut index = index;
        let mut pipeline = IqPipeline::new(&mut adapter, &mut demods, &mut index, rate, clock);
        collect_iq_frames(&mut pipeline, 0.0, 0.0, |_, _, _| Ok(vec![()])).unwrap()[0].0
    }
    #[test]
    fn live_timestamp_is_system_time_even_with_wrong_rates_and_sample_counts() {
        let before = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs_f64();
        for (rate, count) in [(1, 1_000_000), (62500, 0), (6_000_000, 900_000_000)] {
            let ctx = emit(EventClock::System, rate, count);
            let after = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs_f64();
            assert!(ctx.timestamp_unix >= before && ctx.timestamp_unix <= after);
            assert_eq!(ctx.time_source, "system");
        }
    }
    #[test]
    fn file_sample_clock_remains_separate_and_explicitly_labeled() {
        let ctx = emit(
            EventClock::Samples(UNIX_EPOCH + Duration::from_secs(100)),
            10,
            9,
        );
        assert_eq!(ctx.timestamp_unix, 101.0);
        assert_eq!(ctx.time_source, "run_start_samples");
    }
}
