//! The §18 required outputs: hand-rolled SVG figures and markdown tables.
//!
//! Every figure here is a pure function of a [`LoadedRun`] plus, where §18 asks
//! for forward leverage, a saved [`LeverageMeasurements`].  Nothing in this
//! module enumerates, mines, or attempts a task — redrawing a figure can change
//! its layout but never its numbers.
//!
//! # Why the SVG is written by hand
//!
//! For the same reason `mincost::write_histogram` is: the crate has exactly two
//! dependencies and byte-level output is frozen.  A plotting crate would put
//! the appearance of every published figure at the mercy of a minor-version
//! bump, and would buy nothing that a few hundred lines of `write!` do not.
//! [`Panel`] is the whole abstraction — a data-to-pixel mapping with axes — and
//! each figure below is a handful of calls against it.
//!
//! # Honesty rules encoded here rather than left to the caller
//!
//! `ORACLE` is labelled *(diagnostic)* in every table and legend it appears in;
//! it reads regime structure and is not a learned policy, and a reader
//! comparing it to `FLAT` without that label is being misled by the figure.
//!
//! §18.4's recursive-reuse figure renders a **zero report** when no promotion
//! satisfies §12.8, rather than falling back to a graph of nested macros whose
//! held-out utility was never measured.  Nesting is easy to draw and easy to
//! mistake for hierarchy; the spec asks for the count, so the count is what a
//! zero result gets.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use crate::analysis::{
    BOOTSTRAP_SEED_PURPOSE, ConceptLeverage, LeverageMeasurements, LoadedRun, RecursiveEvent,
    RecursiveReuseReport,
};
use crate::errors::AnalysisError;
use crate::metrics::{
    self, ConceptLifecycle, GainSummary, LibraryDynamics, RunIndex, adaptation, cumulative_regret,
    library_dynamics, run_meta_cost, solve_rates, transfer_gains,
};
use crate::rng::Rng;
use crate::schemas::{ConfigValue, Policy as PolicyName, canonical_config_serialization};
use crate::stats::{
    BootstrapConfig, ConfidenceInterval, LeverageObservation, bootstrap_median, bootstrap_rng,
    spearman_stream_bootstrap,
};
use crate::taskgen::Regime;

/// Files [`write_all`] produces, relative to the run's `analysis/` directory.
pub const PRIMARY_FIGURE_FILE: &str = "primary_figure.svg";
pub const POLICY_TABLE_FILE: &str = "policy_comparison.md";
pub const POLICY_TABLE_JSON_FILE: &str = "policy_comparison.json";
pub const COMPRESSION_LEVERAGE_FILE: &str = "compression_leverage.svg";
pub const RECURSIVE_REUSE_FILE: &str = "recursive_reuse.svg";
pub const RECURSIVE_REUSE_TABLE_FILE: &str = "recursive_reuse.md";

/// Bootstrap draws for the descriptive bands in the primary figure.
///
/// The preregistration's 10,000 draws govern the primary contrasts; these are
/// the same machinery at the same confidence level, applied to a descriptive
/// time series, and are labelled as such on the figure.
const FIGURE_BOOTSTRAP_DRAWS: usize = 10_000;
const CONFIDENCE_LEVEL: f64 = 0.95;
/// Tasks between evaluated band points; the lines themselves are full-resolution.
const BAND_STRIDE: usize = 5;

/// Trailing window for the rolling median in panel 1, in tasks.
///
/// One checkpoint block: the shortest window over which a policy could have
/// changed its library, so a bump in the curve lines up with a decision.
const ROLLING_WINDOW: usize = 25;

// ---------------------------------------------------------------------------
// Palette
// ---------------------------------------------------------------------------

/// One stable colour per condition, used by every figure and legend.
fn policy_color(policy: PolicyName) -> &'static str {
    match policy {
        PolicyName::Flat => "#79706E",
        PolicyName::Oracle => "#B279A2",
        PolicyName::FrozenC => "#F58518",
        PolicyName::AppendC => "#E45756",
        PolicyName::HistoryC => "#54A24B",
        PolicyName::WindowC => "#4C78A8",
        PolicyName::ReplayC => "#72B7B2",
    }
}

fn regime_color(regime: Regime) -> &'static str {
    match regime {
        Regime::P => "#4C78A8",
        Regime::S => "#F58518",
        Regime::T => "#E45756",
        Regime::PReturn => "#54A24B",
        Regime::Mix => "#B279A2",
    }
}

/// `ORACLE` never appears in a figure or table without this suffix.
fn policy_label(policy: PolicyName) -> String {
    if policy == PolicyName::Oracle {
        format!("{} (diagnostic)", policy.name())
    } else {
        policy.name().to_owned()
    }
}

/// Conditions plotted against `FLAT`: everything except `FLAT` itself.
fn contrast_policies(index: &RunIndex<'_>) -> Vec<PolicyName> {
    index
        .policies()
        .into_iter()
        .filter(|policy| *policy != metrics::BASELINE_POLICY)
        .collect()
}

// ---------------------------------------------------------------------------
// SVG primitives
// ---------------------------------------------------------------------------

/// An SVG document under construction.
struct Svg {
    body: String,
}

impl Svg {
    fn new(width: f64, height: f64) -> Self {
        let mut body = String::new();
        let _ = write!(
            body,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}" font-family="sans-serif" font-size="12">"#
        );
        body.push_str(r#"<rect width="100%" height="100%" fill="white"/>"#);
        Self { body }
    }

    fn finish(mut self) -> String {
        self.body.push_str("</svg>\n");
        self.body
    }

    fn text(&mut self, x: f64, y: f64, anchor: &str, size: f64, fill: &str, text: &str) {
        let _ = write!(
            self.body,
            r#"<text x="{x:.2}" y="{y:.2}" text-anchor="{anchor}" font-size="{size}" fill="{fill}">{}</text>"#,
            escape(text)
        );
    }

    fn bold_text(&mut self, x: f64, y: f64, anchor: &str, size: f64, fill: &str, text: &str) {
        let _ = write!(
            self.body,
            r#"<text x="{x:.2}" y="{y:.2}" text-anchor="{anchor}" font-size="{size}" font-weight="bold" fill="{fill}">{}</text>"#,
            escape(text)
        );
    }

    fn rotated_text(&mut self, x: f64, y: f64, size: f64, text: &str) {
        let _ = write!(
            self.body,
            r#"<text x="{x:.2}" y="{y:.2}" text-anchor="middle" font-size="{size}" transform="rotate(-90 {x:.2} {y:.2})">{}</text>"#,
            escape(text)
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn line(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, stroke: &str, width: f64, dash: &str) {
        let _ = write!(
            self.body,
            r#"<line x1="{x1:.2}" y1="{y1:.2}" x2="{x2:.2}" y2="{y2:.2}" stroke="{stroke}" stroke-width="{width}"{}/>"#,
            dash_attribute(dash)
        );
    }

    fn rect(&mut self, x: f64, y: f64, width: f64, height: f64, fill: &str, opacity: f64) {
        let _ = write!(
            self.body,
            r#"<rect x="{x:.2}" y="{y:.2}" width="{width:.2}" height="{height:.2}" fill="{fill}" fill-opacity="{opacity}"/>"#
        );
    }

    fn circle(&mut self, x: f64, y: f64, radius: f64, fill: &str, opacity: f64) {
        let _ = write!(
            self.body,
            r##"<circle cx="{x:.2}" cy="{y:.2}" r="{radius:.2}" fill="{fill}" fill-opacity="{opacity}" stroke="#333333" stroke-width="0.5"/>"##
        );
    }

    fn polyline(&mut self, points: &[(f64, f64)], stroke: &str, width: f64, dash: &str) {
        if points.len() < 2 {
            return;
        }
        self.body.push_str(r#"<polyline fill="none" points=""#);
        for (x, y) in points {
            let _ = write!(self.body, "{x:.2},{y:.2} ");
        }
        let _ = write!(
            self.body,
            r#"" stroke="{stroke}" stroke-width="{width}"{}/>"#,
            dash_attribute(dash)
        );
    }

    fn polygon(&mut self, points: &[(f64, f64)], fill: &str, opacity: f64) {
        if points.len() < 3 {
            return;
        }
        self.body.push_str(r#"<polygon points=""#);
        for (x, y) in points {
            let _ = write!(self.body, "{x:.2},{y:.2} ");
        }
        let _ = write!(
            self.body,
            r#"" fill="{fill}" fill-opacity="{opacity}" stroke="none"/>"#
        );
    }

    /// An arrow-headed edge, for the §18.4 dependency graph.
    fn arrow(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, stroke: &str) {
        let (dx, dy) = (x2 - x1, y2 - y1);
        let length = (dx * dx + dy * dy).sqrt().max(1e-9);
        let (ux, uy) = (dx / length, dy / length);
        let tip = (x2 - ux * 4.0, y2 - uy * 4.0);
        self.line(x1, y1, tip.0, tip.1, stroke, 1.5, "");
        let head = 7.0;
        let wing = 3.5;
        let base = (tip.0 - ux * head, tip.1 - uy * head);
        self.polygon(
            &[
                tip,
                (base.0 - uy * wing, base.1 + ux * wing),
                (base.0 + uy * wing, base.1 - ux * wing),
            ],
            stroke,
            1.0,
        );
    }
}

fn dash_attribute(dash: &str) -> String {
    if dash.is_empty() {
        String::new()
    } else {
        format!(r#" stroke-dasharray="{dash}""#)
    }
}

fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            other => escaped.push(other),
        }
    }
    escaped
}

/// A rectangular plotting area with a linear data-to-pixel mapping.
#[derive(Debug, Clone, Copy)]
struct Panel {
    left: f64,
    top: f64,
    width: f64,
    height: f64,
    x_min: f64,
    x_max: f64,
    y_min: f64,
    y_max: f64,
}

impl Panel {
    fn px(&self, x: f64) -> f64 {
        if (self.x_max - self.x_min).abs() < f64::EPSILON {
            return self.left;
        }
        self.left + (x - self.x_min) / (self.x_max - self.x_min) * self.width
    }

    fn py(&self, y: f64) -> f64 {
        if (self.y_max - self.y_min).abs() < f64::EPSILON {
            return self.top + self.height;
        }
        self.top + self.height - (y - self.y_min) / (self.y_max - self.y_min) * self.height
    }

    fn bottom(&self) -> f64 {
        self.top + self.height
    }

    fn right(&self) -> f64 {
        self.left + self.width
    }

    /// Axes, a y-tick ladder, and an optional zero rule.
    fn draw_axes(&self, svg: &mut Svg, ticks: usize, format: impl Fn(f64) -> String) {
        svg.line(
            self.left,
            self.bottom(),
            self.right(),
            self.bottom(),
            "#444444",
            1.0,
            "",
        );
        svg.line(
            self.left,
            self.top,
            self.left,
            self.bottom(),
            "#444444",
            1.0,
            "",
        );
        for step in 0..=ticks {
            let value = self.y_min + (self.y_max - self.y_min) * step as f64 / ticks as f64;
            let y = self.py(value);
            svg.line(self.left, y, self.right(), y, "#EEEEEE", 1.0, "");
            svg.text(
                self.left - 6.0,
                y + 4.0,
                "end",
                11.0,
                "#444444",
                &format(value),
            );
        }
        if self.y_min < 0.0 && self.y_max > 0.0 {
            let zero = self.py(0.0);
            svg.line(self.left, zero, self.right(), zero, "#999999", 1.0, "4 3");
        }
    }

    /// Vertical regime boundaries with a label band along the top.
    fn draw_regime_boundaries(&self, svg: &mut Svg, spans: &[(Regime, usize, usize)]) {
        for (regime, start, end) in spans {
            let x0 = self.px(*start as f64);
            let x1 = self.px(*end as f64);
            svg.rect(
                x0,
                self.top,
                x1 - x0,
                self.height,
                regime_color(*regime),
                0.05,
            );
            if *start > 0 {
                svg.line(x0, self.top, x0, self.bottom(), "#BBBBBB", 1.0, "5 4");
            }
            svg.text(
                (x0 + x1) / 2.0,
                self.top - 4.0,
                "middle",
                11.0,
                regime_color(*regime),
                regime.label(),
            );
        }
    }
}

/// Round a data range outward so the axis does not clip the extremes.
fn padded_range(values: impl IntoIterator<Item = f64>) -> (f64, f64) {
    let mut low = f64::INFINITY;
    let mut high = f64::NEG_INFINITY;
    for value in values {
        if value.is_finite() {
            low = low.min(value);
            high = high.max(value);
        }
    }
    if !low.is_finite() || !high.is_finite() {
        return (0.0, 1.0);
    }
    if (high - low).abs() < f64::EPSILON {
        let magnitude = high.abs().max(1.0) * 0.1;
        return (low - magnitude, high + magnitude);
    }
    let pad = (high - low) * 0.08;
    (low - pad, high + pad)
}

/// Compact magnitude formatting, so a cumulative-cost axis stays readable.
fn format_si(value: f64) -> String {
    let magnitude = value.abs();
    let (scaled, suffix) = if magnitude >= 1e9 {
        (value / 1e9, "G")
    } else if magnitude >= 1e6 {
        (value / 1e6, "M")
    } else if magnitude >= 1e3 {
        (value / 1e3, "k")
    } else {
        (value, "")
    };
    format!("{scaled:.1}{suffix}")
}

fn format_thousands(value: i64) -> String {
    let negative = value < 0;
    let digits = value.unsigned_abs().to_string();
    let mut grouped = String::new();
    for (position, digit) in digits.chars().enumerate() {
        if position > 0 && (digits.len() - position).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    if negative {
        format!("−{grouped}")
    } else {
        grouped
    }
}

fn format_optional(value: Option<f64>, decimals: usize) -> String {
    value.map_or_else(|| "—".to_owned(), |value| format!("{value:.decimals$}"))
}

// ---------------------------------------------------------------------------
// Shared series construction
// ---------------------------------------------------------------------------

/// A per-task or per-checkpoint summary across streams, with a bootstrap band.
struct Series {
    /// The across-stream median at every x position.
    point: Vec<Option<f64>>,
    /// Bootstrap interval at every `BAND_STRIDE`-th x position that has one.
    band: Vec<(usize, ConfidenceInterval)>,
}

impl Series {
    fn values(&self) -> impl Iterator<Item = f64> + '_ {
        self.point
            .iter()
            .filter_map(|value| *value)
            .chain(self.band.iter().flat_map(|(_, ci)| [ci.lower, ci.upper]))
    }
}

/// Summarize a per-stream matrix (`streams × positions`) across streams.
///
/// The line is the across-stream median; the band is its percentile bootstrap
/// over streams, which is the §13.1 replication unit.  Bands are evaluated on a
/// stride because a 95% interval at every one of 500 task positions is 500
/// bootstraps for a ribbon whose width changes slowly.
fn summarize_across_streams(
    per_stream: &[Vec<Option<f64>>],
    stride: usize,
    config: &BootstrapConfig,
    rng: &mut Rng,
) -> Result<Series, AnalysisError> {
    let length = per_stream.iter().map(Vec::len).max().unwrap_or(0);
    let mut point = Vec::with_capacity(length);
    let mut band = Vec::new();
    for position in 0..length {
        let column: Vec<f64> = per_stream
            .iter()
            .filter_map(|stream| stream.get(position).copied().flatten())
            .collect();
        point.push(crate::stats::median(&column));
        if !column.is_empty() && position % stride == 0 {
            band.push((position, bootstrap_median(&column, config, rng)?));
        }
    }
    Ok(Series { point, band })
}

/// Draw a band as a filled ribbon and the point series as a line.
fn draw_series(svg: &mut Svg, panel: &Panel, series: &Series, color: &str, dash: &str) {
    if !series.band.is_empty() {
        let mut ring: Vec<(f64, f64)> = series
            .band
            .iter()
            .map(|(position, ci)| (panel.px(*position as f64), panel.py(ci.upper)))
            .collect();
        ring.extend(
            series
                .band
                .iter()
                .rev()
                .map(|(position, ci)| (panel.px(*position as f64), panel.py(ci.lower))),
        );
        svg.polygon(&ring, color, 0.15);
    }
    let line: Vec<(f64, f64)> = series
        .point
        .iter()
        .enumerate()
        .filter_map(|(position, value)| {
            value.map(|value| (panel.px(position as f64), panel.py(value)))
        })
        .collect();
    svg.polyline(&line, color, 1.6, dash);
}

/// Contiguous regime spans of the task sequence, as `(regime, start, end)`.
fn regime_spans(run: &LoadedRun) -> Vec<(Regime, usize, usize)> {
    let Some(stream_id) = run.stream_ids().first().copied() else {
        return Vec::new();
    };
    let Some(tasks) = run.task_sequence(stream_id) else {
        return Vec::new();
    };
    let mut spans: Vec<(Regime, usize, usize)> = Vec::new();
    for task in tasks {
        match spans.last_mut() {
            Some((regime, _, end)) if *regime == task.regime => *end = task.task_index + 1,
            _ => spans.push((task.regime, task.task_index, task.task_index + 1)),
        }
    }
    spans
}

/// The bootstrap RNG the run froze, so a redrawn band is byte-identical.
fn figure_rng(run: &LoadedRun) -> Rng {
    bootstrap_rng(run.config.random_seed)
}

// ---------------------------------------------------------------------------
// 18.1  Primary multi-panel figure
// ---------------------------------------------------------------------------

/// Render §18.1's multi-panel time series.
///
/// Five panels rather than four: §18.1's third item asks for library size *and*
/// turnover, and overlaying a unitless Jaccard ratio on a concept count makes
/// both harder to read than separating them does.
pub fn primary_figure(run: &LoadedRun) -> Result<String, AnalysisError> {
    let index = RunIndex::new(&run.streams, run.config.budget)?;
    let policies = contrast_policies(&index);
    let spans = regime_spans(run);
    let config = BootstrapConfig::new(FIGURE_BOOTSTRAP_DRAWS, CONFIDENCE_LEVEL)?;
    let mut rng = figure_rng(run);

    let width = 1180.0;
    let left = 92.0;
    let plot_width = width - left - 250.0;
    let mut svg = Svg::new(width, 1300.0);

    svg.bold_text(
        width / 2.0,
        26.0,
        "middle",
        17.0,
        "#111111",
        "Abstraction under drift — library-maintenance policies against FLAT",
    );
    svg.text(
        width / 2.0,
        45.0,
        "middle",
        11.5,
        "#555555",
        &format!(
            "run {} · commit {} · config {} · {} streams × {} tasks · B = {}",
            run.provenance.run_id,
            &run.provenance.code_commit[..run.provenance.code_commit.len().min(12)],
            &run.provenance.configuration_hash[..12],
            run.stream_ids().len(),
            run.task_sequence(0).map_or(0, <[_]>::len),
            format_thousands(run.config.budget as i64),
        ),
    );

    // Panel 1 — rolling median transfer gain --------------------------------
    let mut gains: BTreeMap<PolicyName, Series> = BTreeMap::new();
    for policy in &policies {
        let mut per_stream = Vec::new();
        for stream_id in index.stream_ids() {
            let pairs = index.paired(*policy, stream_id)?;
            let raw: Vec<f64> = pairs
                .iter()
                .map(metrics::PairedTask::transfer_gain)
                .collect();
            per_stream.push(rolling_median(&raw, ROLLING_WINDOW));
        }
        gains.insert(
            *policy,
            summarize_across_streams(&per_stream, BAND_STRIDE, &config, &mut rng)?,
        );
    }
    let (gain_min, gain_max) = padded_range(gains.values().flat_map(Series::values));
    let task_count = run.task_sequence(0).map_or(0, <[_]>::len) as f64;
    let panel_one = Panel {
        left,
        top: 88.0,
        width: plot_width,
        height: 190.0,
        x_min: 0.0,
        x_max: task_count.max(1.0),
        y_min: gain_min,
        y_max: gain_max,
    };
    panel_one.draw_regime_boundaries(&mut svg, &spans);
    panel_one.draw_axes(&mut svg, 4, |value| format!("{value:.2}"));
    draw_task_axis(&mut svg, &panel_one);
    for (policy, series) in &gains {
        draw_series(
            &mut svg,
            &panel_one,
            series,
            policy_color(*policy),
            oracle_dash(*policy),
        );
    }
    panel_title(
        &mut svg,
        &panel_one,
        "1 — rolling median transfer gain vs FLAT",
        &format!(
            "G = log(C*_FLAT + 1) − log(C*_policy + 1), {ROLLING_WINDOW}-task trailing median per \
             stream; line = across-stream median, band = 95% percentile bootstrap over streams"
        ),
    );
    svg.rotated_text(
        28.0,
        panel_one.top + panel_one.height / 2.0,
        12.0,
        "transfer gain G",
    );

    // Panel 2 — cumulative regret -------------------------------------------
    let mut regrets: BTreeMap<PolicyName, Series> = BTreeMap::new();
    for policy in &policies {
        let mut per_stream = Vec::new();
        for series in cumulative_regret(&index, *policy)? {
            per_stream.push(series.cumulative.iter().map(|v| Some(*v as f64)).collect());
        }
        regrets.insert(
            *policy,
            summarize_across_streams(&per_stream, BAND_STRIDE, &config, &mut rng)?,
        );
    }
    let (regret_min, regret_max) = padded_range(regrets.values().flat_map(Series::values));
    let panel_two = Panel {
        left,
        top: 348.0,
        width: plot_width,
        height: 190.0,
        x_min: 0.0,
        x_max: task_count.max(1.0),
        y_min: regret_min,
        y_max: regret_max,
    };
    panel_two.draw_regime_boundaries(&mut svg, &spans);
    panel_two.draw_axes(&mut svg, 4, format_si);
    draw_task_axis(&mut svg, &panel_two);
    for (policy, series) in &regrets {
        draw_series(
            &mut svg,
            &panel_two,
            series,
            policy_color(*policy),
            oracle_dash(*policy),
        );
    }
    panel_title(
        &mut svg,
        &panel_two,
        "2 — cumulative charged-cost regret vs FLAT",
        "running Σ (C*_policy − C*_FLAT); below zero means the policy searched less than FLAT",
    );
    svg.rotated_text(
        28.0,
        panel_two.top + panel_two.height / 2.0,
        12.0,
        "cumulative regret (logical candidates)",
    );

    // Panels 3 and 4 — library size and turnover ----------------------------
    let dynamics: Vec<LibraryDynamics> = run.streams.iter().map(library_dynamics).collect();
    let checkpoint_size = run.checkpoint_size();
    let learners: Vec<PolicyName> = policies
        .iter()
        .copied()
        .filter(|policy| *policy != metrics::BASELINE_POLICY)
        .collect();

    let mut sizes: BTreeMap<PolicyName, Series> = BTreeMap::new();
    let mut turnovers: BTreeMap<PolicyName, Series> = BTreeMap::new();
    for policy in &learners {
        let selected: Vec<&LibraryDynamics> = dynamics
            .iter()
            .filter(|entry| entry.policy == *policy)
            .collect();
        let size_matrix: Vec<Vec<Option<f64>>> = selected
            .iter()
            .map(|entry| {
                entry
                    .checkpoints
                    .iter()
                    .map(|checkpoint| Some(checkpoint.active_count as f64))
                    .collect()
            })
            .collect();
        let turnover_matrix: Vec<Vec<Option<f64>>> = selected
            .iter()
            .map(|entry| {
                entry
                    .checkpoints
                    .iter()
                    .map(|checkpoint| checkpoint.jaccard_turnover)
                    .collect()
            })
            .collect();
        sizes.insert(
            *policy,
            summarize_across_streams(&size_matrix, 1, &config, &mut rng)?,
        );
        turnovers.insert(
            *policy,
            summarize_across_streams(&turnover_matrix, 1, &config, &mut rng)?,
        );
    }

    let checkpoints = sizes.values().map(|s| s.point.len()).max().unwrap_or(1);
    let checkpoint_axis = |panel: &Panel, svg: &mut Svg| {
        for checkpoint in 0..checkpoints {
            if checkpoint % 4 != 0 {
                continue;
            }
            let x = panel.px(checkpoint as f64);
            svg.text(
                x,
                panel.bottom() + 15.0,
                "middle",
                10.5,
                "#666666",
                &format!("{}", checkpoint * checkpoint_size),
            );
        }
    };

    let (size_min, size_max) = padded_range(
        sizes
            .values()
            .flat_map(Series::values)
            .chain([0.0, f64::from(run.config.library_bound)]),
    );
    let panel_three = Panel {
        left,
        top: 616.0,
        width: plot_width,
        height: 140.0,
        x_min: 0.0,
        x_max: (checkpoints.saturating_sub(1)) as f64,
        y_min: size_min.max(0.0),
        y_max: size_max,
    };
    panel_three.draw_regime_boundaries(
        &mut svg,
        &checkpoint_spans(&spans, checkpoint_size, checkpoints),
    );
    panel_three.draw_axes(&mut svg, 4, |value| format!("{value:.1}"));
    let bound = f64::from(run.config.library_bound);
    if bound <= panel_three.y_max {
        let y = panel_three.py(bound);
        svg.line(
            panel_three.left,
            y,
            panel_three.right(),
            y,
            "#B03A2E",
            1.0,
            "2 3",
        );
        svg.text(
            panel_three.right() - 4.0,
            y - 4.0,
            "end",
            10.0,
            "#B03A2E",
            &format!("N = {} (rebuilding policies)", run.config.library_bound),
        );
    }
    for (policy, series) in &sizes {
        draw_series(
            &mut svg,
            &panel_three,
            series,
            policy_color(*policy),
            oracle_dash(*policy),
        );
    }
    checkpoint_axis(&panel_three, &mut svg);
    panel_title(
        &mut svg,
        &panel_three,
        "3 — active library size",
        "concepts active at each checkpoint; across-stream median with 95% bootstrap band. N \
         bounds the policies that rebuild; APPEND-C appends ≤ M per checkpoint and never \
         removes, so it is unbounded by design (§10.4).",
    );
    svg.rotated_text(
        28.0,
        panel_three.top + panel_three.height / 2.0,
        12.0,
        "active concepts",
    );

    let panel_four = Panel {
        left,
        top: 836.0,
        width: plot_width,
        height: 130.0,
        x_min: 0.0,
        x_max: (checkpoints.saturating_sub(1)) as f64,
        y_min: 0.0,
        y_max: 1.0,
    };
    panel_four.draw_regime_boundaries(
        &mut svg,
        &checkpoint_spans(&spans, checkpoint_size, checkpoints),
    );
    panel_four.draw_axes(&mut svg, 4, |value| format!("{value:.2}"));
    for (policy, series) in &turnovers {
        draw_series(
            &mut svg,
            &panel_four,
            series,
            policy_color(*policy),
            oracle_dash(*policy),
        );
    }
    checkpoint_axis(&panel_four, &mut svg);
    panel_title(
        &mut svg,
        &panel_four,
        "4 — library turnover",
        "Jaccard turnover 1 − |A ∩ B| / |A ∪ B| against the previous checkpoint's concept set",
    );
    svg.rotated_text(
        28.0,
        panel_four.top + panel_four.height / 2.0,
        12.0,
        "turnover",
    );

    // Panel 5 — REPLAY-C concept timeline -----------------------------------
    let panel_five = Panel {
        left,
        top: 1046.0,
        width: plot_width,
        height: 160.0,
        x_min: 0.0,
        x_max: (checkpoints.saturating_sub(1)) as f64,
        y_min: 0.0,
        y_max: 1.0,
    };
    draw_replay_timeline(
        &mut svg,
        &panel_five,
        &dynamics,
        &checkpoint_spans(&spans, checkpoint_size, checkpoints),
        checkpoint_size,
    );

    draw_legend(&mut svg, width - 236.0, 96.0, &policies);
    svg.text(
        width / 2.0,
        1284.0,
        "middle",
        11.5,
        "#555555",
        "Panels 1–2: task index. Panels 3–5: checkpoint, labelled by the task it follows.",
    );

    Ok(svg.finish())
}

/// Task-index ticks for the two task-resolution panels.
fn draw_task_axis(svg: &mut Svg, panel: &Panel) {
    let mut task = 0.0;
    while task <= panel.x_max {
        svg.text(
            panel.px(task),
            panel.bottom() + 15.0,
            "middle",
            10.5,
            "#666666",
            &format!("{task:.0}"),
        );
        task += 100.0;
    }
}

/// `ORACLE` is drawn dashed everywhere, so it never reads as a learned policy.
fn oracle_dash(policy: PolicyName) -> &'static str {
    if policy == PolicyName::Oracle {
        "6 3"
    } else {
        ""
    }
}

fn panel_title(svg: &mut Svg, panel: &Panel, title: &str, subtitle: &str) {
    svg.bold_text(
        panel.left,
        panel.top - 26.0,
        "start",
        13.0,
        "#111111",
        title,
    );
    svg.text(
        panel.left,
        panel.top - 13.0,
        "start",
        10.5,
        "#666666",
        subtitle,
    );
}

/// Map task-indexed regime spans onto the checkpoint axis.
fn checkpoint_spans(
    spans: &[(Regime, usize, usize)],
    checkpoint_size: usize,
    checkpoints: usize,
) -> Vec<(Regime, usize, usize)> {
    if checkpoint_size == 0 {
        return Vec::new();
    }
    spans
        .iter()
        .map(|(regime, start, end)| {
            (
                *regime,
                (start / checkpoint_size).min(checkpoints.saturating_sub(1)),
                (end.div_ceil(checkpoint_size)).min(checkpoints.saturating_sub(1)),
            )
        })
        .collect()
}

/// Trailing rolling median; `None` until a full window is available.
fn rolling_median(values: &[f64], window: usize) -> Vec<Option<f64>> {
    (0..values.len())
        .map(|position| {
            if position + 1 < window {
                None
            } else {
                GainSummary::of(&values[position + 1 - window..=position])
                    .map(|summary| summary.median)
            }
        })
        .collect()
}

/// §18.1's fourth item: `REPLAY-C` concept entry, survival, death, reappearance.
///
/// One stream, because a lifecycle is a property of a lineage and averaging
/// twelve of them would erase exactly the death-and-return pattern the panel
/// exists to show.  The stream is chosen by median concept diversity — not by
/// which one looks best — and the choice is printed on the panel.
fn draw_replay_timeline(
    svg: &mut Svg,
    panel: &Panel,
    dynamics: &[LibraryDynamics],
    spans: &[(Regime, usize, usize)],
    checkpoint_size: usize,
) {
    let mut candidates: Vec<&LibraryDynamics> = dynamics
        .iter()
        .filter(|entry| entry.policy == PolicyName::ReplayC)
        .collect();
    candidates.sort_by_key(|entry| (entry.concepts.len(), entry.stream_id));
    let Some(chosen) = candidates.get(candidates.len() / 2).copied() else {
        panel_title(
            svg,
            panel,
            "5 — REPLAY-C concept timeline",
            "no REPLAY-C condition present in this run",
        );
        return;
    };

    panel_title(
        svg,
        panel,
        &format!(
            "5 — REPLAY-C concept timeline (stream {}, the median-diversity stream)",
            chosen.stream_id
        ),
        "bar = active; ● entry, ○ death, ◆ reappearance; a gap between bars is a death that ended",
    );
    panel.draw_regime_boundaries(svg, spans);
    svg.line(
        panel.left,
        panel.bottom(),
        panel.right(),
        panel.bottom(),
        "#444444",
        1.0,
        "",
    );

    let concepts = &chosen.concepts;
    if concepts.is_empty() {
        svg.text(
            panel.left + panel.width / 2.0,
            panel.top + panel.height / 2.0,
            "middle",
            12.0,
            "#B03A2E",
            "no concept was ever active — a mining blackout, reported not hidden",
        );
        return;
    }

    let mut ordered: Vec<&ConceptLifecycle> = concepts.iter().collect();
    ordered.sort_by(|left, right| {
        (left.created, &left.concept_id).cmp(&(right.created, &right.concept_id))
    });
    let row_height = (panel.height / ordered.len() as f64).min(14.0);
    let bar_height = (row_height * 0.62).max(2.0);

    for (row, concept) in ordered.iter().enumerate() {
        let y = panel.top + row as f64 * row_height + row_height / 2.0;
        let color = concept_row_color(row);
        // One filled bar per contiguous run of active checkpoints.
        let mut run_start: Option<usize> = None;
        let mut previous: Option<usize> = None;
        let draw_run = |svg: &mut Svg, start: usize, end: usize| {
            let x0 = panel.px(start as f64);
            // A concept active at the final checkpoint has no next checkpoint to
            // end at, so clamp rather than letting the bar overrun the axis.
            let x1 = panel.px(end as f64).min(panel.right()).max(x0 + 2.0);
            svg.rect(x0, y - bar_height / 2.0, x1 - x0, bar_height, color, 0.85);
        };
        for checkpoint in &concept.active_checkpoints {
            match previous {
                Some(last) if *checkpoint == last + 1 => {}
                Some(last) => {
                    draw_run(svg, run_start.unwrap_or(last), last + 1);
                    run_start = Some(*checkpoint);
                }
                None => run_start = Some(*checkpoint),
            }
            previous = Some(*checkpoint);
        }
        if let (Some(start), Some(last)) = (run_start, previous) {
            draw_run(svg, start, last + 1);
        }

        svg.circle(panel.px(concept.created as f64), y, 3.0, color, 1.0);
        if let Some(died) = concept.died {
            let x = panel.px(died as f64);
            let _ = write!(
                svg.body,
                r#"<circle cx="{x:.2}" cy="{y:.2}" r="3" fill="white" stroke="{color}" stroke-width="1.4"/>"#
            );
        }
        for reappearance in &concept.reappeared {
            let x = panel.px(*reappearance as f64);
            svg.polygon(
                &[(x, y - 4.0), (x + 4.0, y), (x, y + 4.0), (x - 4.0, y)],
                color,
                1.0,
            );
        }
        if row_height >= 9.0 {
            svg.text(
                panel.left - 6.0,
                y + 3.5,
                "end",
                8.5,
                "#444444",
                &short_concept(&concept.concept_id),
            );
        }
    }

    for checkpoint in 0..=(panel.x_max as usize) {
        if checkpoint % 4 != 0 {
            continue;
        }
        svg.text(
            panel.px(checkpoint as f64),
            panel.bottom() + 15.0,
            "middle",
            10.5,
            "#666666",
            &format!("{}", checkpoint * checkpoint_size),
        );
    }
    svg.text(
        panel.left + panel.width / 2.0,
        panel.bottom() + 30.0,
        "middle",
        11.5,
        "#333333",
        "task index at checkpoint",
    );
}

fn concept_row_color(row: usize) -> &'static str {
    const ROW_COLORS: [&str; 8] = [
        "#4C78A8", "#F58518", "#54A24B", "#B279A2", "#72B7B2", "#E45756", "#9D755D", "#BAB0AC",
    ];
    ROW_COLORS[row % ROW_COLORS.len()]
}

/// Concept ids are 64-bit hex; the first eight characters identify them here.
fn short_concept(concept_id: &str) -> String {
    concept_id.chars().take(11).collect()
}

fn draw_legend(svg: &mut Svg, x: f64, y: f64, policies: &[PolicyName]) {
    svg.bold_text(x, y, "start", 12.0, "#111111", "Condition");
    let mut row = y + 18.0;
    svg.line(
        x,
        row - 4.0,
        x + 22.0,
        row - 4.0,
        policy_color(PolicyName::Flat),
        2.0,
        "",
    );
    svg.text(
        x + 28.0,
        row,
        "start",
        11.0,
        "#333333",
        "FLAT (baseline, y = 0)",
    );
    for policy in policies {
        row += 18.0;
        svg.line(
            x,
            row - 4.0,
            x + 22.0,
            row - 4.0,
            policy_color(*policy),
            2.0,
            oracle_dash(*policy),
        );
        svg.text(
            x + 28.0,
            row,
            "start",
            11.0,
            "#333333",
            &policy_label(*policy),
        );
    }
    row += 26.0;
    svg.text(
        x,
        row,
        "start",
        10.0,
        "#666666",
        "ORACLE reads regime structure;",
    );
    svg.text(
        x,
        row + 12.0,
        "start",
        10.0,
        "#666666",
        "it bounds available",
    );
    svg.text(
        x,
        row + 24.0,
        "start",
        10.0,
        "#666666",
        "leverage, it does not learn.",
    );
}

// ---------------------------------------------------------------------------
// 18.2  Policy comparison table
// ---------------------------------------------------------------------------

/// Everything §18.2 asks for, as markdown and as machine-readable JSON.
pub struct PolicyComparison {
    pub markdown: String,
    pub json: ConfigValue,
}

/// Build §18.2's comparison across every condition in the run.
pub fn policy_comparison(run: &LoadedRun) -> Result<PolicyComparison, AnalysisError> {
    let index = RunIndex::new(&run.streams, run.config.budget)?;
    let policies: Vec<PolicyName> = index.policies().into_iter().collect();
    let rates = solve_rates(&index);
    let meta = run_meta_cost(&run.streams, f64::NAN);
    let dynamics: Vec<LibraryDynamics> = run.streams.iter().map(library_dynamics).collect();
    let regimes: Vec<Regime> = rates
        .keys()
        .map(|cell| cell.regime)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let mut markdown = String::new();
    let _ = writeln!(markdown, "# Policy comparison (§18.2)\n");
    let _ = writeln!(
        markdown,
        "Run `{}`, commit `{}`, config hash `{}`, manifest hash `{}`.\n",
        run.provenance.run_id,
        run.provenance.code_commit,
        run.provenance.configuration_hash,
        run.provenance.benchmark_manifest_hash
    );
    let _ = writeln!(
        markdown,
        "`ORACLE` is a regime-aware **diagnostic**, not a learned policy. Every gain and \
         regret below is measured against `FLAT` on the identical task sequence, stream by \
         stream. An unsolved task is charged exactly `B = {}`.\n",
        format_thousands(run.config.budget as i64)
    );

    // Table 1 — headline ----------------------------------------------------
    let mut json_rows: Vec<ConfigValue> = Vec::new();
    let _ = writeln!(markdown, "## Overall\n");
    let _ = writeln!(
        markdown,
        "| Condition | Solved | Solve rate | Cumulative charged cost | Regret vs FLAT | \
         Median G (all tasks) | Median G (both solved) |"
    );
    let _ = writeln!(markdown, "|---|---:|---:|---:|---:|---:|---:|");
    for policy in &policies {
        let mut solved = 0usize;
        let mut attempted = 0usize;
        let mut charged = 0i128;
        for stream_id in index.stream_ids() {
            let condition = index.condition(*policy, stream_id)?;
            attempted += condition.task_metrics.len();
            solved += condition
                .task_metrics
                .iter()
                .filter(|task| task.solved)
                .count();
            charged += condition
                .task_metrics
                .iter()
                .map(|task| i128::from(task.charged_cost))
                .sum::<i128>();
        }
        let regret: i64 = cumulative_regret(&index, *policy)?
            .iter()
            .map(metrics::RegretSeries::total)
            .sum();
        let reports = transfer_gains(&index, *policy)?;
        let all_median = crate::stats::median(
            &reports
                .iter()
                .filter_map(|report| report.all_tasks.as_ref().map(|summary| summary.median))
                .collect::<Vec<_>>(),
        );
        let both_median = crate::stats::median(
            &reports
                .iter()
                .filter_map(|report| report.both_solved.as_ref().map(|summary| summary.median))
                .collect::<Vec<_>>(),
        );
        let rate = solved as f64 / attempted.max(1) as f64;
        let _ = writeln!(
            markdown,
            "| `{}` | {} / {} | {:.2}% | {} | {} | {} | {} |",
            policy_label(*policy),
            format_thousands(solved as i64),
            format_thousands(attempted as i64),
            rate * 100.0,
            format_thousands(charged as i64),
            format_thousands(regret),
            format_optional(all_median, 4),
            format_optional(both_median, 4),
        );
        json_rows.push(ConfigValue::map([
            ("policy", ConfigValue::str(policy.name())),
            (
                "is_diagnostic",
                ConfigValue::Bool(*policy == PolicyName::Oracle),
            ),
            ("solved", ConfigValue::Int(solved as i64)),
            ("attempted", ConfigValue::Int(attempted as i64)),
            ("solve_rate", ConfigValue::Float(rate)),
            ("cumulative_charged_cost", ConfigValue::Int(charged as i64)),
            ("regret_vs_flat", ConfigValue::Int(regret)),
            (
                "median_gain_all_tasks",
                all_median.map_or(ConfigValue::Null, ConfigValue::Float),
            ),
            (
                "median_gain_both_solved",
                both_median.map_or(ConfigValue::Null, ConfigValue::Float),
            ),
        ]));
    }

    // Table 2 — solve rate by regime ----------------------------------------
    let _ = writeln!(markdown, "\n## Solve rate by regime\n");
    let _ = write!(markdown, "| Condition |");
    for regime in &regimes {
        let _ = write!(markdown, " {} |", regime.label());
    }
    let _ = writeln!(markdown);
    let _ = write!(markdown, "|---|");
    for _ in &regimes {
        let _ = write!(markdown, "---:|");
    }
    let _ = writeln!(markdown);
    let mut regime_rates: Vec<ConfigValue> = Vec::new();
    for policy in &policies {
        let _ = write!(markdown, "| `{}` |", policy_label(*policy));
        let mut cells = BTreeMap::new();
        for regime in &regimes {
            let mut solved = 0usize;
            let mut attempted = 0usize;
            for (cell, count) in &rates {
                if cell.policy == *policy && cell.regime == *regime {
                    solved += count.solved;
                    attempted += count.attempted;
                }
            }
            let rate = solved as f64 / attempted.max(1) as f64;
            let _ = write!(markdown, " {:.2}% |", rate * 100.0);
            cells.insert(regime.label().to_owned(), ConfigValue::Float(rate));
        }
        let _ = writeln!(markdown);
        regime_rates.push(ConfigValue::map([
            ("policy", ConfigValue::str(policy.name())),
            ("solve_rate", ConfigValue::Map(cells)),
        ]));
    }

    // Table 3 — median transfer gain by regime ------------------------------
    let _ = writeln!(
        markdown,
        "\n## Median transfer gain by regime\n\nAcross-stream median of each stream's \
         within-regime median `G`. Positive favours the policy.\n"
    );
    let _ = write!(markdown, "| Condition |");
    for regime in &regimes {
        let _ = write!(markdown, " {} |", regime.label());
    }
    let _ = writeln!(markdown);
    let _ = write!(markdown, "|---|");
    for _ in &regimes {
        let _ = write!(markdown, "---:|");
    }
    let _ = writeln!(markdown);
    let mut regime_gains: Vec<ConfigValue> = Vec::new();
    for policy in &policies {
        let reports = transfer_gains(&index, *policy)?;
        let _ = write!(markdown, "| `{}` |", policy_label(*policy));
        let mut cells = BTreeMap::new();
        for regime in &regimes {
            let per_stream: Vec<f64> = reports
                .iter()
                .filter_map(|report| report.by_regime.get(regime).map(|s| s.median))
                .collect();
            let value = crate::stats::median(&per_stream);
            let _ = write!(markdown, " {} |", format_optional(value, 4));
            cells.insert(
                regime.label().to_owned(),
                value.map_or(ConfigValue::Null, ConfigValue::Float),
            );
        }
        let _ = writeln!(markdown);
        regime_gains.push(ConfigValue::map([
            ("policy", ConfigValue::str(policy.name())),
            ("median_transfer_gain", ConfigValue::Map(cells)),
        ]));
    }

    // Table 4 — adaptation ---------------------------------------------------
    let _ = writeln!(
        markdown,
        "\n## Initial shift penalty and recovery (§12.5)\n\nInitial shift penalty is the \
         across-stream median of the median `G` over the first {} tasks of a regime. Recovery \
         time is the across-stream median offset at which a {}-task rolling median first came \
         within {} log units of the regime's offline steady state and stayed there; `—` means \
         no stream recovered by that definition.\n",
        metrics::INITIAL_SHIFT_TASKS,
        metrics::RECOVERY_WINDOW_TASKS,
        metrics::RECOVERY_TOLERANCE_LOG_UNITS,
    );
    let _ = write!(markdown, "| Condition |");
    for regime in &regimes {
        let _ = write!(
            markdown,
            " {} penalty | {} recovery |",
            regime.label(),
            regime.label()
        );
    }
    let _ = writeln!(markdown);
    let _ = write!(markdown, "|---|");
    for _ in &regimes {
        let _ = write!(markdown, "---:|---:|");
    }
    let _ = writeln!(markdown);
    let mut adaptation_rows: Vec<ConfigValue> = Vec::new();
    for policy in &policies {
        let rows = adaptation(&index, *policy)?;
        let _ = write!(markdown, "| `{}` |", policy_label(*policy));
        let mut cells = BTreeMap::new();
        for regime in &regimes {
            let penalties: Vec<f64> = rows
                .iter()
                .filter(|row| row.regime == *regime)
                .filter_map(|row| row.initial_shift_penalty)
                .collect();
            let recoveries: Vec<f64> = rows
                .iter()
                .filter(|row| row.regime == *regime)
                .filter_map(|row| row.recovery_time.map(|value| value as f64))
                .collect();
            let penalty = crate::stats::median(&penalties);
            let recovery = crate::stats::median(&recoveries);
            let _ = write!(
                markdown,
                " {} | {} |",
                format_optional(penalty, 4),
                recovery.map_or_else(
                    || "—".to_owned(),
                    |value| format!(
                        "{value:.1} ({}/{} streams)",
                        recoveries.len(),
                        rows.iter().filter(|row| row.regime == *regime).count()
                    )
                ),
            );
            cells.insert(
                regime.label().to_owned(),
                ConfigValue::map([
                    (
                        "initial_shift_penalty",
                        penalty.map_or(ConfigValue::Null, ConfigValue::Float),
                    ),
                    (
                        "recovery_time",
                        recovery.map_or(ConfigValue::Null, ConfigValue::Float),
                    ),
                    (
                        "streams_recovered",
                        ConfigValue::Int(recoveries.len() as i64),
                    ),
                ]),
            );
        }
        let _ = writeln!(markdown);
        adaptation_rows.push(ConfigValue::map([
            ("policy", ConfigValue::str(policy.name())),
            ("by_regime", ConfigValue::Map(cells)),
        ]));
    }

    // Table 5 — library dynamics --------------------------------------------
    let _ = writeln!(markdown, "\n## Library size and turnover (§12.6)\n");
    let _ = writeln!(
        markdown,
        "`APPEND-C` is unbounded by design: it appends at most `M = {}` concepts per checkpoint \
         and never removes one, so the active bound `N = {}` constrains only the conditions that \
         rebuild.\n",
        run.config.append_per_checkpoint, run.config.library_bound
    );
    let _ = writeln!(
        markdown,
        "| Condition | Mean active size | Final active size | Mean Jaccard turnover | \
         Distinct concepts / stream | Deaths | Reappearances |"
    );
    let _ = writeln!(markdown, "|---|---:|---:|---:|---:|---:|---:|");
    let mut library_rows: Vec<ConfigValue> = Vec::new();
    for policy in &policies {
        let selected: Vec<&LibraryDynamics> = dynamics
            .iter()
            .filter(|entry| entry.policy == *policy)
            .collect();
        let sizes: Vec<f64> = selected
            .iter()
            .flat_map(|entry| entry.checkpoints.iter())
            .map(|checkpoint| checkpoint.active_count as f64)
            .collect();
        let finals: Vec<f64> = selected
            .iter()
            .filter_map(|entry| entry.checkpoints.last())
            .map(|checkpoint| checkpoint.active_count as f64)
            .collect();
        let turnover: Vec<f64> = selected
            .iter()
            .flat_map(|entry| entry.checkpoints.iter())
            .filter_map(|checkpoint| checkpoint.jaccard_turnover)
            .collect();
        let distinct: Vec<f64> = selected
            .iter()
            .map(|entry| entry.concepts.len() as f64)
            .collect();
        let deaths: usize = selected
            .iter()
            .flat_map(|entry| entry.concepts.iter())
            .filter(|concept| concept.died.is_some())
            .count();
        let reappearances: usize = selected
            .iter()
            .flat_map(|entry| entry.concepts.iter())
            .map(|concept| concept.reappeared.len())
            .sum();
        let _ = writeln!(
            markdown,
            "| `{}` | {} | {} | {} | {} | {deaths} | {reappearances} |",
            policy_label(*policy),
            format_optional(crate::stats::mean(&sizes), 2),
            format_optional(crate::stats::mean(&finals), 2),
            format_optional(crate::stats::mean(&turnover), 3),
            format_optional(crate::stats::mean(&distinct), 2),
        );
        library_rows.push(ConfigValue::map([
            ("policy", ConfigValue::str(policy.name())),
            (
                "mean_active_size",
                crate::stats::mean(&sizes).map_or(ConfigValue::Null, ConfigValue::Float),
            ),
            (
                "mean_jaccard_turnover",
                crate::stats::mean(&turnover).map_or(ConfigValue::Null, ConfigValue::Float),
            ),
            (
                "mean_distinct_concepts",
                crate::stats::mean(&distinct).map_or(ConfigValue::Null, ConfigValue::Float),
            ),
            ("deaths", ConfigValue::Int(deaths as i64)),
            ("reappearances", ConfigValue::Int(reappearances as i64)),
        ]));
    }

    // Table 6 — meta-cost ----------------------------------------------------
    let _ = writeln!(
        markdown,
        "\n## Mining and pricing meta-cost (§12.9)\n\n`pricing_seconds` is charged to whichever \
         condition first enumerated a vocabulary, so a condition that reused an earlier one's \
         library looks free; `cache hits` is printed beside it so that is visible rather than \
         convincing. `selection_seconds` and the candidate counts are never shared.\n"
    );
    let _ = writeln!(
        markdown,
        "| Condition | Selection s | Max checkpoint s | Pricing s | Pricing calls | Cache hits | \
         Libraries priced | Candidates proposed | Shortlisted | Exactly scored | Failures |"
    );
    let _ = writeln!(
        markdown,
        "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|"
    );
    let mut meta_rows: Vec<ConfigValue> = Vec::new();
    for policy in &policies {
        let Some(cost) = meta.by_policy.get(policy) else {
            continue;
        };
        let _ = writeln!(
            markdown,
            "| `{}` | {:.2} | {:.3} | {:.2} | {} | {} | {} | {} | {} | {} | {} |",
            policy_label(*policy),
            cost.selection_seconds,
            cost.max_checkpoint_selection_seconds,
            cost.pricing_seconds,
            cost.pricing_calls,
            cost.pricing_cache_hits,
            cost.libraries_priced,
            format_thousands(cost.candidates_proposed as i64),
            format_thousands(cost.candidates_shortlisted as i64),
            format_thousands(cost.candidates_exactly_scored as i64),
            cost.library_failures,
        );
        meta_rows.push(ConfigValue::map([
            ("policy", ConfigValue::str(policy.name())),
            (
                "selection_seconds",
                ConfigValue::Float(cost.selection_seconds),
            ),
            ("pricing_seconds", ConfigValue::Float(cost.pricing_seconds)),
            ("pricing_calls", ConfigValue::Int(cost.pricing_calls as i64)),
            (
                "pricing_cache_hits",
                ConfigValue::Int(cost.pricing_cache_hits as i64),
            ),
            (
                "libraries_priced",
                ConfigValue::Int(cost.libraries_priced as i64),
            ),
            (
                "candidates_proposed",
                ConfigValue::Int(cost.candidates_proposed as i64),
            ),
            (
                "candidates_shortlisted",
                ConfigValue::Int(cost.candidates_shortlisted as i64),
            ),
            (
                "candidates_exactly_scored",
                ConfigValue::Int(cost.candidates_exactly_scored as i64),
            ),
            (
                "library_failures",
                ConfigValue::Int(cost.library_failures as i64),
            ),
            (
                "resource_ceiling_failures",
                ConfigValue::Int(cost.resource_ceiling_failures as i64),
            ),
        ]));
    }

    let json = ConfigValue::map([
        ("adaptation", ConfigValue::List(adaptation_rows)),
        ("library_dynamics", ConfigValue::List(library_rows)),
        ("meta_cost", ConfigValue::List(meta_rows)),
        ("overall", ConfigValue::List(json_rows)),
        (
            "provenance",
            ConfigValue::map([
                (
                    "benchmark_manifest_hash",
                    ConfigValue::str(&run.provenance.benchmark_manifest_hash),
                ),
                ("code_commit", ConfigValue::str(&run.provenance.code_commit)),
                (
                    "configuration_hash",
                    ConfigValue::str(&run.provenance.configuration_hash),
                ),
                ("run_id", ConfigValue::str(&run.provenance.run_id)),
            ]),
        ),
        ("solve_rate_by_regime", ConfigValue::List(regime_rates)),
        ("transfer_gain_by_regime", ConfigValue::List(regime_gains)),
    ]);

    Ok(PolicyComparison { markdown, json })
}

// ---------------------------------------------------------------------------
// 18.3  Compression versus leverage
// ---------------------------------------------------------------------------

/// A one-line §12.7 summary of in-sample against forward leverage.
///
/// This is the comparison the negative compression/leverage correlation is
/// about: a concept that compresses its own corpus and then saves nothing has
/// overfit it, and the two medians side by side are the cheapest way to say so.
pub fn corpus_versus_forward(leverage: &LeverageMeasurements) -> String {
    let collect = |select: fn(&ConceptLeverage) -> Option<f64>| -> Vec<f64> {
        leverage.rows.iter().filter_map(select).collect()
    };
    let corpus = collect(|row| row.corpus_leverage);
    let next = collect(|row| row.next_block_leverage);
    let holdout = collect(|row| row.holdout_leverage);
    format!(
        "median leverage — mining corpus (in-sample) {}, next block {}, same-regime holdout {}",
        format_optional(crate::stats::median(&corpus), 4),
        format_optional(crate::stats::median(&next), 4),
        format_optional(crate::stats::median(&holdout), 4),
    )
}

/// The §12.7 correlation as reported on §18.3's figure.
pub struct CompressionLeverage {
    pub svg: String,
    /// Spearman ρ of promotion utility against next-block leverage, with a
    /// stream-grouped bootstrap interval — the preregistered contrast 5.
    pub next_block_correlation: Option<crate::stats::CorrelationEstimate>,
    /// The same against same-regime holdout leverage (§12.7 secondary).
    pub holdout_correlation: Option<crate::stats::CorrelationEstimate>,
}

/// Render §18.3: compression score against forward leverage.
pub fn compression_leverage(
    run: &LoadedRun,
    leverage: &LeverageMeasurements,
) -> Result<CompressionLeverage, AnalysisError> {
    let config = BootstrapConfig::new(FIGURE_BOOTSTRAP_DRAWS, CONFIDENCE_LEVEL)?;
    let mut rng = figure_rng(run);

    let next_observations: Vec<LeverageObservation> = leverage
        .rows
        .iter()
        .filter_map(|row| {
            row.next_block_leverage.map(|value| LeverageObservation {
                stream_id: row.stream_id,
                compression: row.promotion_net_utility as f64,
                leverage: value,
            })
        })
        .collect();
    let holdout_observations: Vec<LeverageObservation> = leverage
        .rows
        .iter()
        .filter_map(|row| {
            row.holdout_leverage.map(|value| LeverageObservation {
                stream_id: row.stream_id,
                compression: row.promotion_net_utility as f64,
                leverage: value,
            })
        })
        .collect();

    let next_block_correlation = (!next_observations.is_empty())
        .then(|| spearman_stream_bootstrap(&next_observations, &config, &mut rng))
        .transpose()?;
    let holdout_correlation = (!holdout_observations.is_empty())
        .then(|| spearman_stream_bootstrap(&holdout_observations, &config, &mut rng))
        .transpose()?;

    let width = 1180.0;
    let height = 620.0;
    let mut svg = Svg::new(width, height);
    svg.bold_text(
        width / 2.0,
        26.0,
        "middle",
        17.0,
        "#111111",
        "Retrospective compression versus forward leverage (§18.3)",
    );
    svg.text(
        width / 2.0,
        45.0,
        "middle",
        11.5,
        "#555555",
        &format!(
            "{} promotions, {} distinct concepts individually priced as base vs base + concept at B = {} · run {}",
            leverage.rows.len(),
            leverage.concepts_priced,
            format_thousands(leverage.budget as i64),
            leverage.run_id
        ),
    );

    let panel_width = 420.0;
    let left_panel = scatter_panel(92.0, 96.0, panel_width, 420.0, leverage, |row| {
        row.next_block_leverage
    });
    draw_scatter(
        &mut svg,
        &left_panel,
        leverage,
        |row| row.next_block_leverage,
        "Next-block leverage (preregistered)",
        "median charged log gain over the next 25 chronological tasks",
        next_block_correlation.as_ref(),
    );

    let right_panel = scatter_panel(
        92.0 + panel_width + 130.0,
        96.0,
        panel_width,
        420.0,
        leverage,
        |row| row.holdout_leverage,
    );
    draw_scatter(
        &mut svg,
        &right_panel,
        leverage,
        |row| row.holdout_leverage,
        "Same-regime holdout leverage (secondary)",
        "median charged log gain on same-regime tasks from every other stream",
        holdout_correlation.as_ref(),
    );

    draw_scatter_legend(&mut svg, width - 190.0, 120.0);
    svg.text(
        width / 2.0,
        height - 32.0,
        "middle",
        11.0,
        "#555555",
        "Compression score is the miner's exact MDL net utility at promotion. Only the most \
         extreme and most misleading concepts are labelled.",
    );
    // The in-sample comparison belongs on this figure even though neither axis
    // plots it: it is what turns a negative correlation into a mechanism.
    svg.text(
        width / 2.0,
        height - 15.0,
        "middle",
        11.0,
        "#333333",
        &corpus_versus_forward(leverage),
    );

    Ok(CompressionLeverage {
        svg: svg.finish(),
        next_block_correlation,
        holdout_correlation,
    })
}

fn scatter_panel(
    left: f64,
    top: f64,
    width: f64,
    height: f64,
    leverage: &LeverageMeasurements,
    value: impl Fn(&ConceptLeverage) -> Option<f64>,
) -> Panel {
    let (x_min, x_max) = padded_range(
        leverage
            .rows
            .iter()
            .map(|row| row.promotion_net_utility as f64),
    );
    let (y_min, y_max) = padded_range(leverage.rows.iter().filter_map(&value));
    Panel {
        left,
        top,
        width,
        height,
        x_min,
        x_max,
        y_min: y_min.min(0.0),
        y_max: y_max.max(0.0),
    }
}

fn draw_scatter(
    svg: &mut Svg,
    panel: &Panel,
    leverage: &LeverageMeasurements,
    value: impl Fn(&ConceptLeverage) -> Option<f64>,
    title: &str,
    subtitle: &str,
    correlation: Option<&crate::stats::CorrelationEstimate>,
) {
    panel.draw_axes(svg, 5, |value| format!("{value:.2}"));
    for step in 0..=4 {
        let x = panel.x_min + (panel.x_max - panel.x_min) * f64::from(step) / 4.0;
        svg.text(
            panel.px(x),
            panel.bottom() + 16.0,
            "middle",
            10.5,
            "#666666",
            &format!("{x:.0}"),
        );
    }
    svg.bold_text(
        panel.left,
        panel.top - 28.0,
        "start",
        13.0,
        "#111111",
        title,
    );
    svg.text(
        panel.left,
        panel.top - 15.0,
        "start",
        10.5,
        "#666666",
        subtitle,
    );
    svg.text(
        panel.left + panel.width / 2.0,
        panel.bottom() + 34.0,
        "middle",
        11.5,
        "#333333",
        "promotion net MDL utility",
    );
    svg.rotated_text(
        panel.left - 46.0,
        panel.top + panel.height / 2.0,
        11.5,
        "median charged log gain",
    );

    if let Some(estimate) = correlation {
        let text = match (estimate.coefficient, estimate.interval) {
            (Some(rho), Some(interval)) => format!(
                "Spearman ρ = {rho:.3}  95% CI [{:.3}, {:.3}]  ({} promotions, {} streams)",
                interval.lower, interval.upper, estimate.pairs, estimate.streams
            ),
            (Some(rho), None) => format!("Spearman ρ = {rho:.3} ({} promotions)", estimate.pairs),
            _ => "Spearman ρ undefined for this sample".to_owned(),
        };
        svg.text(
            panel.left,
            panel.bottom() + 52.0,
            "start",
            11.5,
            "#111111",
            &text,
        );
    }

    for row in &leverage.rows {
        let Some(y) = value(row) else { continue };
        draw_marker(
            svg,
            panel.px(row.promotion_net_utility as f64),
            panel.py(y),
            row.arity,
            regime_color(row.promotion_regime),
        );
    }

    // Label only the extremes: the strongest forward leverage, and the
    // promotions whose high compression score bought a *negative* forward gain.
    // Those two groups are the whole point of the figure — a concept that
    // compressed the corpus well and then cost search effort is the failure
    // mode §12.7 exists to make visible — so nothing in between is labelled.
    let mut scored: Vec<(&ConceptLeverage, f64)> = leverage
        .rows
        .iter()
        .filter_map(|row| value(row).map(|value| (row, value)))
        .collect();
    scored.sort_by(|left, right| right.1.total_cmp(&left.1));

    let mut labelled: BTreeSet<String> = BTreeSet::new();
    let mut placed: Vec<(f64, f64)> = Vec::new();
    for (row, y) in scored.iter().take(3) {
        if labelled.insert(row.concept_id.clone()) {
            label_point(svg, panel, row, *y, "#1B5E20", &mut placed);
        }
    }
    let mut misleading: Vec<(&ConceptLeverage, f64)> = scored
        .iter()
        .filter(|(_, value)| *value < 0.0)
        .copied()
        .collect();
    misleading.sort_by_key(|(row, _)| std::cmp::Reverse(row.promotion_net_utility));
    for (row, y) in misleading.into_iter().take(2) {
        if labelled.insert(row.concept_id.clone()) {
            label_point(svg, panel, row, y, "#B03A2E", &mut placed);
        }
    }
}

/// Place one point label, nudged clear of labels already drawn.
///
/// The interesting points cluster, so an unnudged label lands on top of the one
/// before it and both become unreadable — which is worse than not labelling.
fn label_point(
    svg: &mut Svg,
    panel: &Panel,
    row: &ConceptLeverage,
    y: f64,
    color: &str,
    placed: &mut Vec<(f64, f64)>,
) {
    let x = panel.px(row.promotion_net_utility as f64);
    let anchor = if x > panel.left + panel.width * 0.7 {
        "end"
    } else {
        "start"
    };
    let offset = if anchor == "end" { -7.0 } else { 7.0 };
    let mut text_y = panel.py(y) - 5.0;
    while placed
        .iter()
        .any(|(other_x, other_y)| (other_x - x).abs() < 150.0 && (other_y - text_y).abs() < 11.0)
    {
        text_y -= 12.0;
    }
    placed.push((x, text_y));
    svg.line(x, panel.py(y), x + offset, text_y + 2.0, color, 0.6, "1 2");
    svg.text(
        x + offset,
        text_y,
        anchor,
        9.5,
        color,
        &format!("{} (arity {})", short_concept(&row.concept_id), row.arity),
    );
}

/// Arity is encoded as shape so colour stays free for the motif regime.
fn draw_marker(svg: &mut Svg, x: f64, y: f64, arity: u32, color: &str) {
    match arity {
        1 => svg.circle(x, y, 3.6, color, 0.75),
        2 => svg.polygon(
            &[
                (x - 3.4, y - 3.4),
                (x + 3.4, y - 3.4),
                (x + 3.4, y + 3.4),
                (x - 3.4, y + 3.4),
            ],
            color,
            0.75,
        ),
        _ => svg.polygon(
            &[(x, y - 4.2), (x + 4.0, y + 3.2), (x - 4.0, y + 3.2)],
            color,
            0.75,
        ),
    }
}

fn draw_scatter_legend(svg: &mut Svg, x: f64, y: f64) {
    svg.bold_text(x, y, "start", 12.0, "#111111", "Regime at creation");
    let mut row = y + 18.0;
    for regime in Regime::ALL {
        svg.circle(x + 6.0, row - 4.0, 5.0, regime_color(regime), 0.8);
        svg.text(x + 20.0, row, "start", 11.0, "#333333", regime.label());
        row += 18.0;
    }
    row += 14.0;
    svg.bold_text(x, row, "start", 12.0, "#111111", "Arity");
    row += 18.0;
    for (arity, label) in [(1u32, "1 (circle)"), (2, "2 (square)"), (3, "3 (triangle)")] {
        draw_marker(svg, x + 6.0, row - 4.0, arity, "#555555");
        svg.text(x + 20.0, row, "start", 11.0, "#333333", label);
        row += 18.0;
    }
}

// ---------------------------------------------------------------------------
// 18.4  Recursive reuse
// ---------------------------------------------------------------------------

/// Render §18.4, including the zero case, plus its accompanying tally.
pub fn recursive_reuse_figure(report: &RecursiveReuseReport, run: &LoadedRun) -> String {
    let width = 1180.0;
    let validated = report.validated();
    let headline = report.most_useful();
    let layers = headline.map_or_else(Vec::new, |headline| lineage_layers(report, headline));

    // The figure is exactly as tall as the lineage needs; a fixed canvas would
    // silently clip the deepest row, which is the part §18.4 is about.
    let graph_top = 90.0 + 5.0 * 18.0 + 44.0;
    let height = if layers.is_empty() {
        620.0
    } else {
        graph_top + 40.0 + layers.len() as f64 * LAYER_GAP + 60.0
    };

    let mut svg = Svg::new(width, height);
    svg.bold_text(
        width / 2.0,
        26.0,
        "middle",
        17.0,
        "#111111",
        "Validated recursive-abstraction events (§18.4)",
    );
    svg.text(
        width / 2.0,
        45.0,
        "middle",
        11.5,
        "#555555",
        &format!(
            "run {} · §12.8 requires: mined from ≥3 earlier solutions, used outside its mining \
             corpus, and positive individual leverage on ≥1 held-out group",
            run.provenance.run_id
        ),
    );

    let mut y = 90.0;
    for line in [
        format!("raw promotions: {}", report.raw_promotions),
        format!(
            "promotions whose definition calls another learned concept: {}",
            report.nested_promotions
        ),
        format!("validated events (§12.8.1–3): {}", validated.len()),
        format!(
            "validated events that are also a dependency of another validated event (§12.8.4): {}",
            validated
                .iter()
                .filter(|event| event.has_validated_dependent)
                .count()
        ),
        format!("condition 1 basis: {}", report.corpus_evidence.describe()),
    ] {
        svg.text(92.0, y, "start", 12.0, "#333333", &line);
        y += 18.0;
    }

    let Some(headline) = headline else {
        svg.bold_text(
            width / 2.0,
            height / 2.0,
            "middle",
            22.0,
            "#B03A2E",
            "Zero validated recursive-abstraction events",
        );
        svg.text(
            width / 2.0,
            height / 2.0 + 28.0,
            "middle",
            13.0,
            "#333333",
            "No dependency DAG is drawn. Nesting without measured held-out utility is not \
             evidence of hierarchy (§12.8),",
        );
        svg.text(
            width / 2.0,
            height / 2.0 + 48.0,
            "middle",
            13.0,
            "#333333",
            "so the count above is the whole result rather than a graph of unvalidated macros.",
        );
        return svg.finish();
    };

    draw_lineage_dag(&mut svg, headline, &layers, graph_top, width);
    svg.finish()
}

const LAYER_GAP: f64 = 112.0;
const NODE_HEIGHT: f64 = 66.0;

/// The headline concept's lineage, layered so a caller sits above what it calls.
///
/// "Lineage" is the headline concept together with everything it is built from
/// and everything built from it, within the same condition — a dependency graph
/// that reached across streams or policies would not be one library's history.
fn lineage_layers<'a>(
    report: &'a RecursiveReuseReport,
    headline: &'a RecursiveEvent,
) -> Vec<Vec<&'a RecursiveEvent>> {
    let mut members: BTreeSet<&str> = BTreeSet::new();
    members.insert(headline.concept_id.as_str());
    for concept in headline
        .descendants
        .iter()
        .chain(headline.dependents.iter())
    {
        members.insert(concept.as_str());
    }

    let mut nodes: Vec<&RecursiveEvent> = report
        .events
        .iter()
        .filter(|event| {
            event.stream_id == headline.stream_id
                && event.policy == headline.policy
                && members.contains(event.concept_id.as_str())
        })
        .collect();
    if nodes.is_empty() {
        return Vec::new();
    }
    // Deepest first: a concept that calls three others belongs above one that
    // calls none, so every edge in the drawing points downward.
    nodes.sort_by_key(|event| {
        (
            std::cmp::Reverse(event.descendants.len()),
            event.promotion_checkpoint,
        )
    });
    let mut layers: Vec<Vec<&RecursiveEvent>> = Vec::new();
    let mut current_depth = None;
    for event in nodes {
        if current_depth != Some(event.descendants.len()) {
            current_depth = Some(event.descendants.len());
            layers.push(Vec::new());
        }
        layers.last_mut().expect("layer pushed above").push(event);
    }
    layers
}

/// Draw the dependency DAG of the most useful validated lineage.
fn draw_lineage_dag(
    svg: &mut Svg,
    headline: &RecursiveEvent,
    layers: &[Vec<&RecursiveEvent>],
    top: f64,
    width: f64,
) {
    svg.bold_text(
        92.0,
        top,
        "start",
        14.0,
        "#111111",
        &format!(
            "Most useful validated lineage — stream {}, {}, promoted at checkpoint {} ({}), \
             next-block leverage {}",
            headline.stream_id,
            policy_label(headline.policy),
            headline.promotion_checkpoint,
            headline.promotion_regime.label(),
            format_optional(headline.next_block_leverage, 3),
        ),
    );

    let span = width - 184.0;
    let widest = layers.iter().map(Vec::len).max().unwrap_or(1) as f64;
    // Boxes shrink to fit the busiest layer rather than overlapping it.
    let box_width = (span / (widest + 0.6) - 14.0).clamp(120.0, 250.0);

    let mut positions: BTreeMap<&str, (f64, f64)> = BTreeMap::new();
    for (layer_index, members) in layers.iter().enumerate() {
        let step = span / (members.len() as f64 + 1.0);
        for (position, event) in members.iter().enumerate() {
            positions.insert(
                event.concept_id.as_str(),
                (
                    92.0 + step * (position as f64 + 1.0),
                    top + 40.0 + layer_index as f64 * LAYER_GAP,
                ),
            );
        }
    }

    // Edges first, so the boxes sit on top of them.
    for event in layers.iter().flatten() {
        let Some((x1, y1)) = positions.get(event.concept_id.as_str()).copied() else {
            continue;
        };
        for descendant in &event.descendants {
            let Some((x2, y2)) = positions.get(descendant.as_str()).copied() else {
                continue;
            };
            let (from, to) = if y2 >= y1 {
                (y1 + NODE_HEIGHT / 2.0, y2 - NODE_HEIGHT / 2.0)
            } else {
                (y1 - NODE_HEIGHT / 2.0, y2 + NODE_HEIGHT / 2.0)
            };
            svg.arrow(x1, from, x2, to, "#8899AA");
        }
    }

    for event in layers.iter().flatten() {
        let Some((x, y)) = positions.get(event.concept_id.as_str()).copied() else {
            continue;
        };
        let highlight = event.concept_id == headline.concept_id;
        let fill = if highlight { "#EAF2FB" } else { "#F7F7F7" };
        let stroke = if event.is_validated() {
            "#1B5E20"
        } else {
            "#B03A2E"
        };
        let _ = write!(
            svg.body,
            r#"<rect x="{:.2}" y="{:.2}" width="{box_width:.2}" height="{NODE_HEIGHT}" rx="5" fill="{fill}" stroke="{stroke}" stroke-width="{}"/>"#,
            x - box_width / 2.0,
            y - NODE_HEIGHT / 2.0,
            if highlight { 2.2 } else { 1.2 }
        );
        let top_of_box = y - NODE_HEIGHT / 2.0;
        svg.bold_text(
            x,
            top_of_box + 16.0,
            "middle",
            11.5,
            "#111111",
            &format!(
                "{} (arity {})",
                short_concept(&event.concept_id),
                event.arity
            ),
        );
        svg.text(
            x,
            top_of_box + 31.0,
            "middle",
            10.0,
            "#444444",
            &fit(
                &format!(
                    "created cp {} · utility {}",
                    event.promotion_checkpoint, event.promotion_net_utility
                ),
                box_width,
                10.0,
            ),
        );
        svg.text(
            x,
            top_of_box + 44.0,
            "middle",
            10.0,
            "#444444",
            &fit(
                &format!(
                    "later uses {} · leverage {}",
                    event.uses_outside_corpus,
                    format_optional(event.next_block_leverage, 3)
                ),
                box_width,
                10.0,
            ),
        );
        svg.text(
            x,
            top_of_box + 57.0,
            "middle",
            9.5,
            stroke,
            &fit(
                &if event.is_validated() {
                    format!("validated: {}", event.positive_leverage_groups.join(", "))
                } else {
                    "not validated".to_owned()
                },
                box_width,
                9.5,
            ),
        );
    }

    svg.text(
        92.0,
        top + 40.0 + layers.len() as f64 * LAYER_GAP - 20.0,
        "start",
        11.0,
        "#555555",
        "Arrow points from a concept to the concept it calls. Green border = validated by \
         §12.8.1–3; red = in the lineage but not validated. \"leverage\" is the preregistered \
         next-block measure.",
    );
}

/// Truncate to what fits a box, since the SVG has no text-measurement pass.
///
/// The 0.55 factor is a conservative average advance width for this sans-serif
/// at these sizes: erring narrow trims a label, erring wide overflows the box.
fn fit(text: &str, box_width: f64, font_size: f64) -> String {
    let capacity = ((box_width - 10.0) / (font_size * 0.55)).floor().max(4.0) as usize;
    if text.chars().count() <= capacity {
        return text.to_owned();
    }
    let mut truncated: String = text.chars().take(capacity.saturating_sub(1)).collect();
    truncated.push('…');
    truncated
}

/// §12.8's tally as markdown, including the explicit zero case.
pub fn recursive_reuse_table(report: &RecursiveReuseReport) -> String {
    let mut markdown = String::new();
    let validated = report.validated();
    let _ = writeln!(
        markdown,
        "# Validated recursive-abstraction events (§12.8 / §18.4)\n"
    );
    let _ = writeln!(
        markdown,
        "| Quantity | Count |\n|---|---:|\n| Raw promotions | {} |\n| Promotions calling another \
         learned concept | {} |\n| **Validated events (conditions 1–3)** | **{}** |\n| Validated \
         events that are a dependency of another validated event (condition 4) | {} |\n",
        report.raw_promotions,
        report.nested_promotions,
        validated.len(),
        validated
            .iter()
            .filter(|event| event.has_validated_dependent)
            .count()
    );
    let _ = writeln!(
        markdown,
        "Condition 1 basis: {}.\n",
        report.corpus_evidence.describe()
    );
    let _ = writeln!(
        markdown,
        "Condition 3 counts only **held-out** groups: the next chronological block, same-regime \
         tasks from every other stream, and each strictly later regime. Leverage on the mining \
         corpus is measured (§12.7) and reported, but never counts here — the concept was mined \
         from those tasks, so a gain there is compression, not transfer.\n"
    );

    // Each condition separately, because "427 of 493" is a very different claim
    // depending on which condition is doing the work, and the joint count alone
    // hides that.
    let _ = writeln!(markdown, "## Conditions taken one at a time\n");
    let _ = writeln!(
        markdown,
        "| Condition | Promotions satisfying it |\n|---|---:|"
    );
    let _ = writeln!(
        markdown,
        "| 1. mined from ≥3 earlier task solutions | {} |",
        report
            .events
            .iter()
            .filter(|event| event.mined_from_three_solutions)
            .count()
    );
    let _ = writeln!(
        markdown,
        "| 2. used in a solution outside its mining corpus | {} |",
        report
            .events
            .iter()
            .filter(|event| event.uses_outside_corpus > 0)
            .count()
    );
    let _ = writeln!(
        markdown,
        "| 3. positive individual leverage on ≥1 held-out group | {} |",
        report
            .events
            .iter()
            .filter(|event| !event.positive_leverage_groups.is_empty())
            .count()
    );
    for group in ["next-block", "same-regime holdout"] {
        let _ = writeln!(
            markdown,
            "| 3a. …specifically on the {group} group | {} |",
            report
                .events
                .iter()
                .filter(|event| event
                    .positive_leverage_groups
                    .iter()
                    .any(|name| name == group))
                .count()
        );
    }
    let _ = writeln!(markdown);

    if validated.is_empty() {
        let _ = writeln!(
            markdown,
            "**Zero validated events.** Reported as zero. Dependency depth without measured \
             held-out utility is not evidence of hierarchy, so no graph of nested macros is \
             substituted for this result (§12.8, §18.4)."
        );
        return markdown;
    }

    let _ = writeln!(markdown, "## Validated events\n");
    let _ = writeln!(
        markdown,
        "| Stream | Condition | Concept | Arity | Promoted at | Regime | Utility | Uses outside \
         corpus | Corpus leverage (in-sample) | Next-block leverage | Held-out groups | Calls | \
         Called by |"
    );
    let _ = writeln!(
        markdown,
        "|---:|---|---|---:|---:|---|---:|---:|---:|---:|---|---:|---:|"
    );
    let mut ranked = validated.clone();
    ranked.sort_by(|left, right| {
        right
            .next_block_leverage
            .unwrap_or(f64::NEG_INFINITY)
            .total_cmp(&left.next_block_leverage.unwrap_or(f64::NEG_INFINITY))
    });
    for event in ranked {
        let _ = writeln!(
            markdown,
            "| {} | `{}` | `{}` | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            event.stream_id,
            policy_label(event.policy),
            short_concept(&event.concept_id),
            event.arity,
            event.promotion_checkpoint,
            event.promotion_regime.label(),
            event.promotion_net_utility,
            event.uses_outside_corpus,
            format_optional(event.corpus_leverage, 4),
            format_optional(event.next_block_leverage, 4),
            event.positive_leverage_groups.join(", "),
            event.descendants.len(),
            event.dependents.len(),
        );
    }
    markdown
}

// ---------------------------------------------------------------------------
// Writing everything out
// ---------------------------------------------------------------------------

/// Every §18 output, written into `runs/<run_id>/analysis/`.
pub fn write_all(
    run: &LoadedRun,
    leverage: &LeverageMeasurements,
    report: &RecursiveReuseReport,
    directory: &Path,
) -> Result<Vec<PathBuf>, AnalysisError> {
    fs::create_dir_all(directory)?;
    let mut written = Vec::new();

    let mut write = |name: &str, contents: &str| -> Result<(), AnalysisError> {
        let path = directory.join(name);
        fs::write(&path, contents)?;
        written.push(path);
        Ok(())
    };

    write(PRIMARY_FIGURE_FILE, &primary_figure(run)?)?;

    let comparison = policy_comparison(run)?;
    write(POLICY_TABLE_FILE, &comparison.markdown)?;
    write(
        POLICY_TABLE_JSON_FILE,
        &(canonical_config_serialization(&comparison.json) + "\n"),
    )?;

    let scatter = compression_leverage(run, leverage)?;
    write(COMPRESSION_LEVERAGE_FILE, &scatter.svg)?;

    write(RECURSIVE_REUSE_FILE, &recursive_reuse_figure(report, run))?;
    write(RECURSIVE_REUSE_TABLE_FILE, &recursive_reuse_table(report))?;

    Ok(written)
}

/// A one-line summary of the frozen bootstrap provenance, for the CLI to echo.
pub fn bootstrap_provenance(run: &LoadedRun) -> String {
    match run.provenance.seed(BOOTSTRAP_SEED_PURPOSE) {
        Some(seed) => format!(
            "bootstrap: {FIGURE_BOOTSTRAP_DRAWS} draws at {:.0}%, frozen seed {seed:016x}",
            CONFIDENCE_LEVEL * 100.0
        ),
        None => format!(
            "bootstrap: {FIGURE_BOOTSTRAP_DRAWS} draws at {:.0}%, seed derived from \
             random_seed = {}",
            CONFIDENCE_LEVEL * 100.0,
            run.config.random_seed
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rolling_median_waits_for_a_full_window() {
        let values = [1.0, 2.0, 3.0, 4.0];
        let rolled = rolling_median(&values, 3);
        assert_eq!(rolled, vec![None, None, Some(2.0), Some(3.0)]);
    }

    #[test]
    fn escape_protects_every_xml_metacharacter() {
        assert_eq!(escape("a<b>&\"'"), "a&lt;b&gt;&amp;&quot;&apos;");
    }

    #[test]
    fn oracle_is_always_labelled_a_diagnostic() {
        assert_eq!(policy_label(PolicyName::Oracle), "ORACLE (diagnostic)");
        assert_eq!(policy_label(PolicyName::WindowC), "WINDOW-C");
        assert_eq!(oracle_dash(PolicyName::Oracle), "6 3");
        assert!(oracle_dash(PolicyName::WindowC).is_empty());
    }

    #[test]
    fn panel_maps_data_to_pixels_with_a_flipped_y_axis() {
        let panel = Panel {
            left: 10.0,
            top: 20.0,
            width: 100.0,
            height: 50.0,
            x_min: 0.0,
            x_max: 10.0,
            y_min: 0.0,
            y_max: 1.0,
        };
        assert!((panel.px(5.0) - 60.0).abs() < 1e-9);
        assert!((panel.py(0.0) - 70.0).abs() < 1e-9);
        assert!((panel.py(1.0) - 20.0).abs() < 1e-9);
    }

    #[test]
    fn thousands_formatting_groups_and_keeps_the_sign() {
        assert_eq!(format_thousands(0), "0");
        assert_eq!(format_thousands(1_234_567), "1,234,567");
        assert_eq!(format_thousands(-15_650_538), "−15,650,538");
    }

    #[test]
    fn si_formatting_scales_by_magnitude() {
        assert_eq!(format_si(1_500_000_000.0), "1.5G");
        assert_eq!(format_si(-2_500_000.0), "-2.5M");
        assert_eq!(format_si(12.0), "12.0");
    }
}
