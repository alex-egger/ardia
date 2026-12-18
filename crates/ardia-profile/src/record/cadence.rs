use super::{Deciding, began_in_period, current_period, now_ns};
use crate::FrameSlot;
use parking_lot::Mutex;
use serde_json::{Map, Value, json};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const CAPACITY: usize = 128;
static REPORTING: AtomicBool = AtomicBool::new(false);
static EVENTS: Mutex<VecDeque<DropEvent>> = Mutex::new(VecDeque::new());
static STATS: Mutex<[WindowFps; FrameSlot::COUNT]> =
    Mutex::new([WindowFps::EMPTY; FrameSlot::COUNT]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameActivity {
    ProfileSwipe,
    TabDrag,
    Scroll,
    Animation,
    Keyboard,
    Click,
    Pointer,
    Gesture,
    Drag,
    Redraw,
}

impl FrameActivity {
    const ALL: [Self; 10] = [
        Self::ProfileSwipe,
        Self::TabDrag,
        Self::Scroll,
        Self::Animation,
        Self::Keyboard,
        Self::Click,
        Self::Pointer,
        Self::Gesture,
        Self::Drag,
        Self::Redraw,
    ];

    pub fn from_input(kind: &str) -> Option<Self> {
        Some(match kind {
            "key_down" | "key_up" | "modifiers_changed" => Self::Keyboard,
            "mouse_down" | "mouse_up" | "mouse_pressure" | "long_press" => Self::Click,
            "mouse_move" | "mouse_exited" => Self::Pointer,
            "scroll" => Self::Scroll,
            "pinch" | "back_gesture" | "touch" => Self::Gesture,
            "drag" | "touch_drag" | "file_drop" => Self::Drag,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Self::ProfileSwipe => "profile_swipe",
            Self::TabDrag => "tab_drag",
            Self::Scroll => "scroll",
            Self::Animation => "animation",
            Self::Keyboard => "keyboard",
            Self::Click => "click",
            Self::Pointer => "pointer",
            Self::Gesture => "gesture",
            Self::Drag => "drag",
            Self::Redraw => "redraw",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct FpsTotals {
    intervals: u64,
    elapsed_us: u64,
    budget_us: u64,
    missed: u64,
    dips: u64,
    displayed: u64,
}

fn rate(intervals: u64, micros: u64) -> f64 {
    (intervals as f64 * 10_000_000.0 / micros.max(1) as f64).round() / 10.0
}

impl FpsTotals {
    const EMPTY: Self = Self {
        intervals: 0,
        elapsed_us: 0,
        budget_us: 0,
        missed: 0,
        dips: 0,
        displayed: 0,
    };

    pub(crate) fn write(self, earlier: Self, fields: &mut Map<String, Value>, prefix: &str) {
        let count = self.intervals.saturating_sub(earlier.intervals);
        if count == 0 {
            return;
        }
        let displayed = self.displayed.saturating_sub(earlier.displayed);
        let budget_us = self.budget_us.saturating_sub(earlier.budget_us);
        let source = if displayed == count {
            "displayed"
        } else if displayed == 0 {
            "submitted"
        } else {
            "mixed"
        };
        for (name, value) in [
            (
                "fps",
                json!(rate(
                    count,
                    self.elapsed_us.saturating_sub(earlier.elapsed_us)
                )),
            ),
            ("target_hz", json!(rate(count, budget_us))),
            (
                "frame_budget_ms",
                json!((budget_us as f64 / count as f64).round() / 1000.0),
            ),
            ("fps_intervals", count.into()),
            ("fps_source", source.into()),
            (
                "missed_refreshes",
                self.missed.saturating_sub(earlier.missed).into(),
            ),
            ("fps_dips", self.dips.saturating_sub(earlier.dips).into()),
        ] {
            fields.insert(format!("{prefix}{name}"), value);
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WindowFps {
    total: FpsTotals,
    activity: [FpsTotals; FrameActivity::ALL.len()],
}

impl WindowFps {
    const EMPTY: Self = Self {
        total: FpsTotals::EMPTY,
        activity: [FpsTotals::EMPTY; FrameActivity::ALL.len()],
    };

    pub(crate) fn write(&self, earlier: &Self, fields: &mut Map<String, Value>, prefix: &str) {
        self.total.write(earlier.total, fields, prefix);
        for kind in FrameActivity::ALL {
            let index = kind as usize;
            if self.activity[index].intervals > earlier.activity[index].intervals {
                self.activity[index].write(
                    earlier.activity[index],
                    fields,
                    &format!("{prefix}{}_", kind.name()),
                );
            }
        }
    }
}

pub(crate) fn fps_totals() -> [WindowFps; FrameSlot::COUNT] {
    *STATS.lock()
}

#[derive(Clone, Copy)]
struct Demand {
    site: Option<&'static std::panic::Location<'static>>,
    activity: FrameActivity,
    continuous: bool,
    budget_us: u64,
    work_us: u64,
    period: u64,
    at_ns: u64,
}

#[derive(Clone, Copy)]
struct DropEvent {
    slot: FrameSlot,
    displayed: bool,
    activity: FrameActivity,
    gap_us: u64,
    missed: u64,
    frame: Demand,
}

fn component(site: &std::panic::Location<'_>) -> &'static str {
    let file = site.file();
    let areas = [
        "sidebar",
        "window",
        "settings",
        "omnibox",
        "onboarding",
        "plugins",
        "primitives",
        "bookmarks_bar",
        "ntp",
        "media",
        "import",
        "alert",
        "little_search",
    ];
    let mut parts = file.rsplit(['/', '\\']);
    let leaf = parts.next().unwrap_or_default().trim_end_matches(".rs");
    if let Some(area) = areas.iter().find(|area| **area == leaf) {
        return area;
    }
    parts
        .find_map(|part| areas.iter().find(|area| **area == part).copied())
        .unwrap_or("ui")
}

impl DropEvent {
    fn fields(self) -> Map<String, Value> {
        let mut fields = Map::new();
        fields.insert("window_kind".into(), self.slot.name().into());
        fields.insert("activity".into(), self.activity.name().into());
        if let Some(site) = self.frame.site {
            fields.insert("component".into(), component(site).into());
            fields.insert("request_line".into(), site.line().into());
        }
        fields.insert("target_hz".into(), rate(1, self.frame.budget_us).into());
        fields.insert("work_us".into(), self.frame.work_us.into());
        if self.gap_us == 0 {
            return fields;
        }
        fields.insert(
            "fps_source".into(),
            if self.displayed {
                "displayed"
            } else {
                "submitted"
            }
            .into(),
        );
        fields.insert("fps".into(), rate(1, self.gap_us).into());
        fields.insert("frame_gap_us".into(), self.gap_us.into());
        fields.insert("missed_refreshes".into(), self.missed.into());
        fields
    }
}

#[cfg(test)]
pub(super) fn reset() {
    *STATS.lock() = [WindowFps::EMPTY; FrameSlot::COUNT];
    report_fps(false);
}

pub(crate) fn report_fps(enabled: bool) {
    REPORTING.store(enabled, Ordering::Release);
    let mut queue = EVENTS.lock();
    queue.clear();
    if enabled {
        queue.reserve(CAPACITY);
    }
}

pub(crate) fn take_fps_events(since_ns: u64) -> Vec<(&'static str, Map<String, Value>)> {
    let mut batch = Vec::new();
    batch.extend(EVENTS.lock().drain(..));
    batch
        .into_iter()
        .filter(|e| e.frame.at_ns >= since_ns && e.frame.period == current_period())
        .map(|e| {
            let kind = if e.gap_us == 0 {
                crate::report::SLOW_FRAME_EVENT
            } else {
                crate::report::FPS_EVENT
            };
            (kind, e.fields())
        })
        .collect()
}

#[derive(Default)]
struct Stream {
    demand: Option<Demand>,
    last: Option<(Duration, Demand)>,
    debt_us: i64,
    recovery: u8,
}

impl Stream {
    fn observe(&mut self, at: Duration) -> Option<(Demand, FrameActivity, u64, u64, bool)> {
        let frame = self.demand?;
        if self.last.is_some_and(|(last, _)| at <= last) {
            return None;
        }
        let (last, previous) = self.last.replace((at, frame))?;
        let gap_us = (at - last).as_micros() as u64;
        if previous.budget_us != frame.budget_us
            || previous.period != frame.period
            || (!previous.continuous
                && (previous.activity != frame.activity
                    || !matches!(
                        previous.activity,
                        FrameActivity::Scroll
                            | FrameActivity::ProfileSwipe
                            | FrameActivity::TabDrag
                            | FrameActivity::Pointer
                            | FrameActivity::Gesture
                            | FrameActivity::Drag
                    )))
            || (!previous.continuous && gap_us > previous.budget_us * 6)
            || gap_us > 2_000_000
        {
            self.debt_us = 0;
            self.recovery = 0;
            return None;
        }
        let activity = previous.activity;
        let budget = frame.budget_us as i64;
        let elapsed = gap_us as i64 + self.debt_us;
        let missed = ((elapsed + budget / 2) / budget - 1).max(0);
        self.debt_us = (elapsed - (1 + missed) * budget).clamp(-budget / 2, budget / 2);
        let first = missed > 0 && self.recovery == 0;
        self.recovery = if missed > 0 {
            3
        } else {
            self.recovery.saturating_sub(1)
        };
        Some((
            Demand {
                site: previous.site.or(frame.site),
                ..frame
            },
            activity,
            gap_us,
            missed as u64,
            first,
        ))
    }
}

pub struct FrameCadence {
    slot: FrameSlot,
    stream: Mutex<Stream>,
}

impl FrameCadence {
    pub fn new(slot: FrameSlot) -> Self {
        Self {
            slot,
            stream: Mutex::new(Stream::default()),
        }
    }

    pub fn submit(
        &self,
        refresh: Option<Duration>,
        next: Option<FrameActivity>,
        work: Duration,
        displayed: bool,
    ) {
        self.submit_frame(
            refresh,
            next.unwrap_or(FrameActivity::Redraw),
            next.is_some(),
            None,
            work,
            displayed,
        );
    }

    pub fn submit_frame(
        &self,
        refresh: Option<Duration>,
        activity: FrameActivity,
        continuous: bool,
        site: Option<&'static std::panic::Location<'static>>,
        work: Duration,
        displayed: bool,
    ) {
        let Some(mut stream) = self.stream.try_lock() else {
            return;
        };
        let Some(budget_us) = refresh
            .map(|d| d.as_micros() as u64)
            .filter(|n| (1_000..=100_000).contains(n))
        else {
            *stream = Stream::default();
            return;
        };
        let stamp = now_ns();
        let demand = Demand {
            budget_us,
            activity,
            continuous,
            site,
            work_us: work.as_micros() as u64,
            period: current_period(),
            at_ns: stamp,
        };
        if demand.work_us > budget_us
            && !stream.demand.is_some_and(|prev| {
                prev.continuous
                    || (prev.activity == activity
                        && prev.work_us > prev.budget_us
                        && stamp.saturating_sub(prev.at_ns) < 100_000_000)
            })
        {
            self.enqueue(demand, activity, false, 0, 0);
        }
        stream.demand = Some(demand);
        if !displayed {
            self.observe(&mut stream, Duration::from_nanos(stamp), false);
        }
    }

    pub fn displayed(&self, at: Duration) {
        if let Some(mut stream) = self.stream.try_lock() {
            self.observe(&mut stream, at, true);
        }
    }

    fn observe(&self, stream: &mut Stream, at: Duration, displayed: bool) {
        let Some((frame, activity, gap_us, missed, first)) = stream.observe(at) else {
            return;
        };
        let Some(_deciding) = Deciding::begin() else {
            return;
        };
        if !began_in_period(frame.at_ns, frame.period) {
            return;
        }
        if let Some(mut stats) = STATS.try_lock() {
            let window = &mut stats[self.slot as usize];
            for row in [&mut window.total, &mut window.activity[activity as usize]] {
                row.intervals += 1;
                row.elapsed_us += gap_us;
                row.budget_us += frame.budget_us;
                row.displayed += u64::from(displayed);
                row.missed += missed;
                row.dips += u64::from(first);
            }
        }
        if first {
            self.enqueue(frame, activity, displayed, gap_us, missed);
        }
    }

    fn enqueue(
        &self,
        frame: Demand,
        activity: FrameActivity,
        displayed: bool,
        gap_us: u64,
        missed: u64,
    ) {
        if REPORTING.load(Ordering::Acquire)
            && let Some(mut events) = EVENTS.try_lock()
            && events.len() < CAPACITY
        {
            let wake = events.is_empty();
            events.push_back(DropEvent {
                slot: self.slot,
                displayed,
                activity,
                gap_us,
                missed,
                frame,
            });
            drop(events);
            if wake {
                crate::wake_reporter();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        TELEMETRY_INTERVAL, record,
        report::{FPS_EVENT, Telemetry},
    };

    #[test]
    fn a_dip_wakes_the_reporter_on_the_first_missed_refresh_and_counts_each_loss() {
        let _guard = crate::tests::GLOBALS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        record::reset_for_tests();
        let clock = record::freeze_clock(1_000_000);
        let mut reporter = Telemetry::new(clock.now());
        let mut tick = |epoch| reporter.tick(epoch, clock.now(), TELEMETRY_INTERVAL);
        assert!(tick(Some("a")).is_empty());
        let cadence = FrameCadence::new(FrameSlot::Main);
        let submit = |n| {
            cadence.submit(
                Some(Duration::from_nanos(8_333_333)),
                Some(FrameActivity::ProfileSwipe),
                Duration::from_micros(2750),
                true,
            );
            cadence.displayed(Duration::from_nanos(n * 8_333_333_u64));
        };
        submit(1);
        submit(2);
        submit(2);
        submit(1);
        assert!(tick(Some("a")).is_empty());
        submit(4);
        assert!(crate::wait_report_wake(Some(Duration::ZERO)));
        let events = tick(Some("a"));
        assert_eq!(events.len(), 1);
        let (name, fields) = &events[0];
        assert_eq!(*name, FPS_EVENT);
        assert_eq!(fields["target_hz"], 120.0);
        assert_eq!(fields["fps"], 60.0);
        assert_eq!(fields["fps_source"], "displayed");
        assert_eq!(fields["missed_refreshes"], 1);
        assert_eq!(fields["activity"], "profile_swipe");
        submit(7);
        submit(8);
        submit(9);
        submit(10);
        assert!(tick(Some("a")).is_empty());
        submit(12);
        assert_eq!(tick(Some("a")).len(), 1);
        let window = fps_totals()[FrameSlot::Main as usize];
        let row = window.total;
        assert_eq!(row, window.activity[FrameActivity::ProfileSwipe as usize]);
        assert_eq!((row.intervals, row.missed, row.dips), (7, 4, 2));
        for n in [13, 14, 15, 18] {
            submit(n);
        }
        assert!(tick(Some("b")).is_empty());
        assert!(tick(Some("b")).is_empty());
        assert!(tick(None).is_empty());
        submit(19);
        submit(21);
        assert!(EVENTS.lock().is_empty());
    }

    #[test]
    fn single_frame_work_and_interactive_swipes_have_distinct_reports() {
        let _guard = crate::tests::GLOBALS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        record::reset_for_tests();
        let clock = record::freeze_clock(1_000_000);
        let mut reporter = Telemetry::new(clock.now());
        let mut tick = || reporter.tick(Some("a"), clock.now(), TELEMETRY_INTERVAL);
        assert!(tick().is_empty());
        let cadence = FrameCadence::new(FrameSlot::Main);
        let emit = |activity, us| {
            cadence.submit_frame(
                Some(Duration::from_nanos(8_333_333)),
                activity,
                false,
                Some(std::panic::Location::caller()),
                Duration::from_micros(us),
                false,
            );
        };
        emit(FrameActivity::from_input("key_down").unwrap(), 9_200);
        let events = tick();
        assert_eq!(events.len(), 1);
        let (name, fields) = &events[0];
        assert_eq!(*name, crate::report::SLOW_FRAME_EVENT);
        assert_eq!(fields["activity"], "keyboard");
        assert_eq!(fields["component"], "ui");
        assert_eq!(fields["work_us"], 9_200);
        assert!(!fields.contains_key("fps"));
        assert_eq!(FrameActivity::from_input("unknown"), None);
        clock.advance(Duration::from_secs(1));
        emit(FrameActivity::ProfileSwipe, 2_000);
        clock.advance(Duration::from_micros(16_666));
        emit(FrameActivity::ProfileSwipe, 2_000);
        let events = tick();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, FPS_EVENT);
        let mut fields = Map::new();
        fps_totals()[FrameSlot::Main as usize].write(&WindowFps::EMPTY, &mut fields, "");
        assert_eq!(fields["profile_swipe_fps"], 60.0);
        assert_eq!(fields["profile_swipe_frame_budget_ms"], 8.333);
        assert_eq!(fields["profile_swipe_fps_source"], "submitted");
        assert_eq!(fields["profile_swipe_missed_refreshes"], 1);
    }

    #[test]
    fn idle_hidden_screens_and_display_changes_do_not_report_dips() {
        let _guard = crate::tests::GLOBALS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        record::reset_for_tests();
        let clock = record::freeze_clock(1_000_000);
        let cadence = FrameCadence::new(FrameSlot::Settings);
        let active = Some(FrameActivity::Animation);
        let emit = |hz: u32, next, ms| {
            clock.advance(Duration::from_millis(ms));
            cadence.submit(
                (hz > 0).then(|| Duration::from_secs(1) / hz),
                next,
                Duration::ZERO,
                false,
            );
        };
        emit(60, None, 0);
        emit(60, active, 450);
        emit(60, active, 17);
        emit(120, active, 17);
        emit(0, active, 800);
        emit(144, active, 600);
        emit(144, active, 7);
        emit(144, None, 14);
        emit(144, None, 90);
        let row = fps_totals()[FrameSlot::Settings as usize].total;
        assert_eq!((row.intervals, row.missed, row.displayed), (3, 1, 0));
        let mut fields = Map::new();
        row.write(FpsTotals::default(), &mut fields, "");
        assert_eq!(fields["fps_source"], "submitted");
        assert_eq!(fields["fps"], 78.9);
    }
}
