//! Line charts. Curves pass through every point without overshooting it, and a chart over time
//! glides between samples instead of jumping once a second.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use innovate_core::docker::StatsSample;
use jiff::Timestamp;
use rune::{Color, Easing, El, LineCap, LoopSpec, Path, Shape, ShapeGradient, TextStyle, canvas_with, col, el, row, text};
use rune_kit::Kit;

use crate::app::App;

/// How far a sample may be from a second and still speak for it, before the line breaks.
const REACH: i64 = 3;
/// Seconds kept beyond the left edge, so there's a line to glide out.
const MARGIN: i64 = 8;

/// The stretch of time that container charts share: whole seconds up to the newest sample.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timeline {
    /// The newest second, since the epoch.
    edge: i64,
    /// How many seconds show.
    window: i64,
}

impl Timeline {
    /// The shortest window that holds what was sampled in the last two minutes, so a chart fills up
    /// quickly and then settles.
    pub fn covering(stats: &HashMap<String, VecDeque<StatsSample>>) -> Self {
        let Some(edge) = stats.values().filter_map(|h| h.back()).map(|s| s.at.as_second()).max() else { return Self::default() };
        let recent = stats.values().flatten().map(|s| s.at.as_second()).filter(|at| edge - at <= 120).min().unwrap_or(edge);
        let window = [30, 60, 120].into_iter().find(|w| edge - recent <= *w).unwrap_or(120);
        Self { edge, window }
    }

    /// One value for each second, from just before the left edge. A second with no sample near it is
    /// NaN, which leaves a gap.
    pub fn values(&self, history: &VecDeque<StatsSample>, value: impl Fn(&StatsSample) -> f64) -> Vec<f32> {
        (self.edge - self.window - MARGIN..=self.edge)
            .map(|second| {
                let after = history.partition_point(|s| s.at.as_second() <= second);
                let before = after.checked_sub(1).and_then(|i| history.get(i)).filter(|s| second - s.at.as_second() <= REACH);
                let next = history.get(after).filter(|s| s.at.as_second() - second <= REACH);
                before.or(next).map_or(f32::NAN, |s| value(s) as f32)
            })
            .collect()
    }

    /// Where each of [`Self::values`] sits across the chart, from 0 to 1.
    fn places(&self) -> Vec<f32> {
        let window = self.window.max(1) as f32;
        (-MARGIN..=self.window).map(|second| second as f32 / window).collect()
    }

    fn clock(&self, index: usize) -> String {
        let second = self.edge - self.window - MARGIN + index as i64;
        let at = Timestamp::from_second(second).unwrap_or_default();
        at.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%H:%M:%S").to_string()
    }

    fn marks(&self) -> Vec<(f32, String)> {
        let (far, near) = match self.window {
            120 => ("2 min ago", "1 min ago"),
            60 => ("1 min ago", "30 s ago"),
            _ => ("30 s ago", "15 s ago"),
        };
        vec![(0.0, far.to_owned()), (0.5, near.to_owned()), (1.0, "Now".to_owned())]
    }
}

/// Adds up containers second by second. A second counts those that were sampled near it.
pub fn total<'a>(each: impl Iterator<Item = Vec<f32>> + 'a) -> Vec<f32> {
    each.reduce(|mut sum, values| {
        for (sum, value) in sum.iter_mut().zip(values) {
            *sum = if sum.is_nan() { value } else { *sum + if value.is_nan() { 0.0 } else { value } };
        }
        sum
    })
    .unwrap_or_default()
}

/// A five-second average, weighted to its middle. One-second readings of CPU and traffic are mostly
/// noise; this keeps their shape. Each result depends only on what came before it, so a line never
/// changes once it's drawn.
pub fn steady(values: &[f32]) -> Vec<f32> {
    const WEIGHTS: [f32; 5] = [1.0, 2.0, 3.0, 2.0, 1.0];
    (0..values.len())
        .map(|i| {
            if values[i].is_nan() {
                return f32::NAN;
            }
            let near = WEIGHTS.iter().enumerate().map_while(|(back, weight)| {
                let value = values[i.checked_sub(back)?];
                (!value.is_nan()).then_some((value * weight, weight))
            });
            let (sum, weight) = near.fold((0.0, 0.0), |(sum, total), (value, weight)| (sum + value, total + weight));
            sum / weight
        })
        .collect()
}

/// Remembers what each chart last showed, to glide on from there.
#[derive(Default)]
pub struct Glide(RefCell<HashMap<&'static str, (Timeline, i64)>>);

impl Glide {
    /// How many seconds `key` has to slide to bring in what's new, or zero to just show it. A `held`
    /// chart doesn't slide, nor make up for it when let go.
    fn follow(&self, key: &'static str, now: Timeline, held: bool) -> i64 {
        let mut charts = self.0.borrow_mut();
        let (shown, step) = charts.entry(key).or_default();
        if *shown != now {
            let passed = now.edge - shown.edge;
            // Anything longer means the page was away, so there's nothing to continue from.
            *step = if shown.window == now.window && (1..=REACH).contains(&passed) { passed } else { 0 };
            *shown = now;
        }
        if held {
            *step = 0;
        }
        *step
    }
}

/// A slide that the renderer runs alone. A line crossing the chart in two minutes moves a few pixels
/// a second, so it's drawn no more often than that takes.
#[derive(Clone, Copy)]
struct Slide {
    timeline: Timeline,
    seconds: i64,
}

impl Slide {
    fn apply(self, line: El) -> El {
        let from = self.seconds as f32 / self.timeline.window as f32;
        let rate = match self.timeline.window {
            120 => 15.0,
            60 => 24.0,
            _ => 30.0,
        };
        let spec = LoopSpec::slide(self.seconds as f64, [from, 0.0], [0.0, 0.0]).easing(Easing::LINEAR).fps(rate);
        // A new key for each second starts it again.
        line.key(self.timeline.edge.to_string()).looping(spec).loop_times(1)
    }
}

struct Line {
    name: String,
    values: Vec<f32>,
    colour: Color,
}

type OnHover = Rc<dyn Fn(&mut App, Option<f32>)>;

/// One or more lines over a shared stretch of time.
pub struct Chart {
    key: &'static str,
    label: String,
    height: f32,
    /// Where each value sits across the plot, from 0 to 1.
    places: Vec<f32>,
    /// What the axis says, and where.
    marks: Vec<(f32, String)>,
    clock: Rc<dyn Fn(usize) -> String>,
    lines: Vec<Line>,
    /// The axis goes at least this high, so that almost nothing looks like almost nothing.
    least: f32,
    format: Rc<dyn Fn(f64) -> String>,
    legend: bool,
    hovered: Option<f32>,
    on_hover: Option<OnHover>,
    slide: Option<Slide>,
}

impl Chart {
    fn new(key: &'static str, label: impl Into<String>) -> Self {
        Self {
            key,
            label: label.into(),
            height: 92.0,
            places: Vec::new(),
            marks: Vec::new(),
            clock: Rc::new(|_| String::new()),
            lines: Vec::new(),
            least: 0.0,
            format: Rc::new(|v| format!("{v:.1}")),
            legend: false,
            hovered: None,
            on_hover: None,
            slide: None,
        }
    }

    /// A chart of the last moments that moves as they pass. Its lines come from [`Timeline::values`].
    /// It stays still under the pointer, so that what's `hovered` is what's read out.
    pub fn live(key: &'static str, label: impl Into<String>, timeline: Timeline, glide: &Glide, hovered: Option<f32>) -> Self {
        let seconds = glide.follow(key, timeline, hovered.is_some());
        Self {
            places: timeline.places(),
            marks: timeline.marks(),
            clock: Rc::new(move |i| timeline.clock(i)),
            slide: (seconds > 0).then_some(Slide { timeline, seconds }),
            hovered,
            ..Self::new(key, label)
        }
    }

    /// A chart of evenly spaced values, each with its own label. About `marks` of those show.
    pub fn spaced(key: &'static str, label: impl Into<String>, labels: &[String], marks: usize) -> Self {
        let last = labels.len().saturating_sub(1);
        let place = move |i: usize| if last == 0 { 0.5 } else { i as f32 / last as f32 };
        let mut shown: Vec<usize> = (0..marks).map(|m| (m * last + (marks - 1) / 2) / (marks - 1).max(1)).collect();
        shown.dedup();
        let names = labels.to_vec();
        Self {
            places: (0..labels.len()).map(place).collect(),
            marks: shown.into_iter().filter_map(|i| Some((place(i), labels.get(i)?.clone()))).collect(),
            clock: Rc::new(move |i| names.get(i).cloned().unwrap_or_default()),
            legend: true,
            ..Self::new(key, label)
        }
    }

    pub fn line(mut self, name: impl Into<String>, values: Vec<f32>, colour: Color) -> Self {
        self.lines.push(Line { name: name.into(), values, colour });
        self
    }

    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }

    pub fn least(mut self, top: f32) -> Self {
        self.least = top;
        self
    }

    pub fn format(mut self, format: impl Fn(f64) -> String + 'static) -> Self {
        self.format = Rc::new(format);
        self
    }

    /// Where the pointer is, from 0 to 1, as [`Self::on_hover`] last said.
    pub fn hovered(mut self, at: Option<f32>) -> Self {
        self.hovered = at;
        self
    }

    pub fn on_hover(mut self, f: impl Fn(&mut App, Option<f32>) + 'static) -> Self {
        self.on_hover = Some(Rc::new(f));
        self
    }

    /// The moment under the pointer: its time and each line's value.
    pub fn readout(&self) -> Option<(String, Vec<String>)> {
        let i = self.under_pointer()?;
        Some(((self.clock)(i), self.lines.iter().map(|line| self.value(line, i)).collect()))
    }

    fn under_pointer(&self) -> Option<usize> {
        let at = self.hovered?;
        let apart = |i: &usize| (self.places[*i] - at).abs();
        let i = (0..self.places.len()).filter(|i| self.places[*i] >= 0.0).min_by(|a, b| apart(a).total_cmp(&apart(b)))?;
        self.lines.iter().any(|line| line.values.get(i).is_some_and(|v| v.is_finite())).then_some(i)
    }

    fn value(&self, line: &Line, i: usize) -> String {
        line.values.get(i).filter(|v| v.is_finite()).map_or_else(|| "—".to_owned(), |v| (self.format)(f64::from(*v)))
    }

    pub fn build(self, k: &Kit) -> El {
        let values = || self.lines.iter().flat_map(|line| line.values.iter().copied()).filter(|v| v.is_finite());
        let scale = Scale::covering(values().fold(0.0, f32::min), values().fold(self.least, f32::max));
        let small = k.ty.small;
        let root = col().key(self.key).role("group").label(self.label.clone()).w_full().gap(14.0);
        let root = if self.legend || self.lines.len() > 1 { root.child(self.legend_row(k)) } else { root };

        let line_height = small.line_height;
        let mut axis = col().h(self.height + line_height).mt(-line_height / 2.0).mr(8.0).items_end().justify_between().a11y_hidden();
        for tick in scale.ticks.iter().rev() {
            axis = axis.child(text((self.format)(f64::from(*tick))).font(small).color(k.c.text_weak).single_line());
        }

        let mut plot = el().w_full().h(self.height).child(grid(&scale, k)).child(self.curves(&scale, k));
        if let Some(on_hover) = self.on_hover.clone() {
            let leave = Rc::clone(&on_hover);
            plot = plot
                .on_pointer_move_local(move |s: &mut App, p, _| on_hover(s, Some((p.x / p.w.max(1.0)).clamp(0.0, 1.0))))
                .on_hover_change(move |s: &mut App, inside, _| {
                    if !inside {
                        leave(s, None);
                    }
                });
        }
        let body = col().grow(1.0).min_w(0.0).gap(4.0).child(plot).child(marks(&self.marks, small, k));
        root.child(row().w_full().items_start().child(axis).child(body))
    }

    /// What each line is, and its value under the pointer.
    fn legend_row(&self, k: &Kit) -> El {
        let small = k.ty.small;
        let at = self.under_pointer();
        let mut legend = row().w_full().h(small.line_height).gap(12.0).center_y().min_w(0.0);
        if let Some(i) = at {
            legend = legend.child(text((self.clock)(i)).font(small).color(k.c.text_weak).single_line());
        }
        for line in &self.lines {
            let words = match at {
                Some(i) => format!("{} {}", line.name, self.value(line, i)),
                None if self.lines.len() > 1 => line.name.clone(),
                None => continue,
            };
            let swatch = el().size(8.0, 8.0).radius(2.0).fill(line.colour).a11y_hidden();
            legend =
                legend.child(row().gap(5.0).center_y().child(swatch).child(text(words).font(small).color(k.c.text_base).single_line()));
        }
        legend
    }

    fn curves(&self, scale: &Scale, k: &Kit) -> El {
        let runs: Vec<(Color, Vec<Vec<[f32; 2]>>)> =
            self.lines.iter().map(|line| (line.colour, runs(&self.places, &line.values, |v| 1.0 - scale.fraction(v)))).collect();
        let at = self.under_pointer();
        let guide = at.map(|i| self.places[i]);
        let dots: Vec<([f32; 2], Color)> = at
            .into_iter()
            .flat_map(|i| self.lines.iter().map(move |line| (i, line)))
            .filter_map(|(i, line)| {
                let value = line.values.get(i).filter(|v| v.is_finite())?;
                Some(([self.places[i], 1.0 - scale.fraction(*value)], line.colour))
            })
            .collect();
        // A wash under more than one line would muddy them all.
        let filled = self.lines.len() == 1;
        let (guide_colour, surface) = (k.c.border_base, k.c.layer_01);
        let canvas = canvas_with(move |[w, h], _| {
            let mut shape = Shape::new();
            if let Some(x) = guide {
                shape = shape.line([x * w, 0.0], [x * w, h], 1.0, LineCap::Butt, guide_colour);
            }
            for (colour, runs) in &runs {
                for run in runs {
                    shape = draw(shape, run, [w, h], 1.75, *colour, filled.then_some(0.22));
                }
            }
            for ([x, y], colour) in &dots {
                let at = [x * w, y * h];
                let end = [at[0] + 0.001, at[1]];
                shape = shape.line(at, end, 10.0, LineCap::Round, surface).line(at, end, 7.0, LineCap::Round, *colour);
            }
            shape
        })
        .w_full()
        .h_full();
        let moving = match self.slide {
            Some(slide) => slide.apply(canvas),
            None => canvas,
        };
        // Room for the stroke where a line runs along the top or bottom.
        el().absolute(0.0, -3.0).w_full().h(self.height + 6.0).py(3.0).clip_rounded(0.0).child(moving).a11y_hidden()
    }
}

/// A filled curve through `values`, scaled from zero to `max`, or to the largest when `max` is zero.
pub fn sparkline(timeline: Timeline, values: &[f32], max: f32, colour: Color) -> El {
    let max = if max > 0.0 { max } else { values.iter().copied().filter(|v| v.is_finite()).fold(0.0, f32::max) }.max(f32::EPSILON);
    let runs = runs(&timeline.places(), values, |v| 1.0 - (v / max).clamp(0.0, 1.0));
    let canvas = canvas_with(move |[w, h], _| {
        // Room for the stroke at the top and bottom edges.
        runs.iter().fold(Shape::new(), |shape, run| draw(shape, run, [w, h], 1.25, colour, Some(0.2)))
    });
    row().clip_rounded(0.0).py(1.0).child(canvas.w_full().h_full()).a11y_hidden()
}

fn grid(scale: &Scale, k: &Kit) -> El {
    let (lines, colour) = (scale.ticks.len().saturating_sub(1).max(1), k.c.border_weak);
    canvas_with(move |[w, h], _| {
        (0..=lines).fold(Shape::new(), |shape, i| {
            let y = h * i as f32 / lines as f32;
            shape.line([0.0, y], [w, y], 1.0, LineCap::Butt, colour)
        })
    })
    .absolute(0.0, 0.0)
    .w_full()
    .h_full()
    .a11y_hidden()
}

/// The words under a chart, each centred on its place except at the ends.
fn marks(marks: &[(f32, String)], font: TextStyle, k: &Kit) -> El {
    let mut line = row().w_full().h(font.line_height).a11y_hidden();
    let mut from = 0.0;
    for (at, words) in marks {
        let label = text(words.clone()).font(font).color(k.c.text_weak).single_line().shrink_by(0.0);
        let slot = row().w(0.0).shrink_by(0.0);
        let slot = if *at <= 0.0 {
            slot.justify_start()
        } else if *at >= 1.0 {
            slot.justify_end()
        } else {
            slot.justify_center()
        };
        line = line.child(el().w(0.0).grow(at - from)).child(slot.child(label));
        from = *at;
    }
    line.child(el().w(0.0).grow(1.0 - from))
}

/// The unbroken stretches of a line, as fractions of the plot with y down.
fn runs(places: &[f32], values: &[f32], y: impl Fn(f32) -> f32) -> Vec<Vec<[f32; 2]>> {
    let points: Vec<_> = places.iter().zip(values).map(|(x, v)| v.is_finite().then(|| [*x, y(*v)])).collect();
    points.split(Option::is_none).map(|run| run.iter().flatten().copied().collect::<Vec<_>>()).filter(|run| !run.is_empty()).collect()
}

fn draw(shape: Shape, run: &[[f32; 2]], [w, h]: [f32; 2], width: f32, colour: Color, wash: Option<f32>) -> Shape {
    let points: Vec<[f32; 2]> = run.iter().map(|[x, y]| [x * w, y * h]).collect();
    let (Some(first), Some(last)) = (points.first(), points.last()) else { return Shape::new() };
    if points.len() == 1 {
        return shape.line(*first, [first[0] + 0.001, first[1]], width * 2.0, LineCap::Round, colour);
    }
    let curve = curve(&points);
    let shape = match wash {
        Some(alpha) => {
            let area = curve.clone().line_to([last[0], h]).line_to([first[0], h]).close();
            shape.fill_path_gradient(
                &area,
                ShapeGradient::linear([0.0, 0.0], [0.0, h], [(0.0, colour.alpha(alpha)), (1.0, colour.alpha(0.0))]),
            )
        }
        None => shape,
    };
    shape.stroke_path(&curve, width, LineCap::Round, colour)
}

/// A curve through every point that never swings past one, so it can't invent a peak
/// (Steffen's monotone interpolation).
fn curve(points: &[[f32; 2]]) -> Path {
    let slope = |a: [f32; 2], b: [f32; 2]| (b[1] - a[1]) / (b[0] - a[0]).max(f32::EPSILON);
    let mut tangents = vec![0.0; points.len()];
    for (i, around) in points.windows(3).enumerate() {
        let (before, after) = (slope(around[0], around[1]), slope(around[1], around[2]));
        if before * after > 0.0 {
            let (left, right) = (around[1][0] - around[0][0], around[2][0] - around[1][0]);
            let through = (before * right + after * left) / (left + right);
            tangents[i + 1] = before.signum() * before.abs().min(after.abs()).min(through.abs() / 2.0) * 2.0;
        }
    }
    let Some(first) = points.first() else { return Path::new() };
    points.windows(2).enumerate().fold(Path::new().move_to(*first), |path, (i, pair)| {
        let third = (pair[1][0] - pair[0][0]) / 3.0;
        let leave = [pair[0][0] + third, pair[0][1] + third * tangents[i]];
        let arrive = [pair[1][0] - third, pair[1][1] - third * tangents[i + 1]];
        path.cubic_to(leave, arrive, pair[1])
    })
}

/// A value axis with round, evenly spaced ticks that takes in zero.
#[derive(Debug, PartialEq)]
struct Scale {
    ticks: Vec<f32>,
}

impl Scale {
    fn covering(low: f32, high: f32) -> Self {
        let high = if high > low { high } else { low + 1.0 };
        let rough = f64::from(high - low) / 4.0;
        let power = 10_f64.powf(rough.log10().floor());
        let step = [1.0, 2.0, 2.5, 5.0, 10.0].into_iter().map(|m| m * power).find(|s| *s >= rough * 0.999).unwrap_or(rough);
        let (first, last) = ((f64::from(low) / step).floor() as i32, (f64::from(high) / step - 0.001).ceil() as i32);
        Self { ticks: (first..=last).map(|i| (f64::from(i) * step) as f32).collect() }
    }

    fn fraction(&self, value: f32) -> f32 {
        match self.ticks[..] {
            [low, .., high] => ((value - low) / (high - low)).clamp(0.0, 1.0),
            _ => 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(second: i64, cpu: f64) -> StatsSample {
        StatsSample { at: Timestamp::from_second(second).expect("in range"), cpu_percent: cpu, ..StatsSample::default() }
    }

    fn histories(each: &[&[(i64, f64)]]) -> HashMap<String, VecDeque<StatsSample>> {
        let history = |samples: &[(i64, f64)]| samples.iter().map(|(at, cpu)| sample(*at, *cpu)).collect();
        each.iter().enumerate().map(|(i, samples)| (i.to_string(), history(samples))).collect()
    }

    #[test]
    fn the_window_is_the_shortest_that_holds_recent_samples() {
        assert_eq!(Timeline::covering(&HashMap::new()), Timeline::default());
        assert_eq!(Timeline::covering(&histories(&[&[(1000, 1.0), (1020, 1.0)]])), Timeline { edge: 1020, window: 30 });
        assert_eq!(Timeline::covering(&histories(&[&[(1000, 1.0), (1045, 1.0)]])), Timeline { edge: 1045, window: 60 });
        assert_eq!(Timeline::covering(&histories(&[&[(1000, 1.0)], &[(1100, 1.0)]])), Timeline { edge: 1100, window: 120 });
        // What's left from an earlier visit doesn't stretch it.
        assert_eq!(Timeline::covering(&histories(&[&[(1000, 1.0), (9000, 1.0), (9005, 1.0)]])).window, 30);
    }

    #[test]
    fn values_follow_the_clock_and_break_where_nothing_was_sampled() {
        let stats = histories(&[&[(1000, 1.0), (1001, 2.0), (1003, 4.0), (1020, 9.0)]]);
        let timeline = Timeline::covering(&stats);
        let values = timeline.values(&stats["0"], |s| s.cpu_percent);
        assert_eq!(values.len(), timeline.places().len());
        let at = |second: i64| values[(second - (1020 - 30 - MARGIN)) as usize];
        assert_eq!([at(1000), at(1001), at(1002), at(1003), at(1020)], [1.0, 2.0, 2.0, 4.0, 9.0]);
        assert!(at(1010).is_nan() && at(990).is_nan());
        assert_eq!(timeline.places().last(), Some(&1.0));
    }

    #[test]
    fn containers_sampled_a_moment_apart_add_up_from_the_start() {
        // The second container's first sample is two seconds late, which isn't a jump in memory.
        let stats = histories(&[&[(1000, 5.0), (1001, 5.0), (1002, 5.0)], &[(1002, 7.0)]]);
        let timeline = Timeline::covering(&stats);
        let sum = total(stats.values().map(|h| timeline.values(h, |s| s.cpu_percent)));
        assert_eq!(sum[sum.len() - 3..], [12.0, 12.0, 12.0]);
    }

    #[test]
    fn steadying_calms_a_spike_and_keeps_gaps_and_levels() {
        let calm = steady(&[0.0, 0.0, 0.0, 0.0, 9.0, 0.0, 0.0, 0.0, 0.0]);
        assert_eq!(calm[4..], [1.0, 2.0, 3.0, 2.0, 1.0]);
        let level = steady(&[4.0, f32::NAN, 4.0, 4.0]);
        assert!(level[1].is_nan());
        assert_eq!([level[0], level[2], level[3]], [4.0; 3]);
    }

    #[test]
    fn a_curve_meets_every_point_and_never_passes_one() {
        let points = [[0.0, 0.0], [10.0, 0.0], [20.0, 50.0], [30.0, 50.0], [40.0, 10.0]];
        let [left, top, right, bottom] = curve(&points).bounds().expect("a curve");
        assert_eq!([left, top, right], [0.0, 0.0, 40.0]);
        assert!((bottom - 50.0).abs() < 0.001, "{bottom}");
    }

    #[test]
    fn ticks_are_round_and_take_in_zero() {
        assert_eq!(Scale::covering(0.0, 5.0).ticks, [0.0, 2.0, 4.0, 6.0]);
        assert_eq!(Scale::covering(0.0, 325.0).ticks, [0.0, 100.0, 200.0, 300.0, 400.0]);
        assert_eq!(Scale::covering(-3.0, 4.0).ticks, [-4.0, -2.0, 0.0, 2.0, 4.0]);
        assert_eq!(Scale::covering(0.0, 0.0).ticks.first(), Some(&0.0));
    }

    #[test]
    fn it_glides_only_on_from_what_was_showing() {
        let glide = Glide::default();
        let at = |edge| Timeline { edge, window: 60 };
        assert_eq!(glide.follow("cpu", at(100), false), 0);
        assert_eq!(glide.follow("cpu", at(101), false), 1);
        assert_eq!(glide.follow("cpu", at(101), false), 1, "building the view again keeps the slide");
        assert_eq!(glide.follow("cpu", at(190), false), 0);
    }

    #[test]
    fn it_stays_still_under_the_pointer() {
        let glide = Glide::default();
        let at = |edge| Timeline { edge, window: 60 };
        glide.follow("cpu", at(100), false);
        assert_eq!(glide.follow("cpu", at(101), false), 1);
        assert_eq!(glide.follow("cpu", at(101), true), 0, "a slide under way stops");
        assert_eq!(glide.follow("cpu", at(102), true), 0);
        assert_eq!(glide.follow("cpu", at(102), false), 0, "leaving doesn't replay it");
        assert_eq!(glide.follow("cpu", at(103), false), 1);
    }
}
