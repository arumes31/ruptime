//! Response-time chart drawn as inline SVG (no JS chart library). Data: GET /api/monitors/:id/chart?hours=N,
//! or the beats already in memory for "Recent".
use leptos::prelude::*;
use ruptime_core::{ChartPoint, Heartbeat, Status};

use super::format::{fmt_datetime, fmt_ping};
use crate::i18n::t;
use crate::{api, state};

const W: f64 = 800.0;
const H: f64 = 220.0;
const PAD_L: f64 = 48.0;
const PAD_B: f64 = 22.0;
const PAD_T: f64 = 8.0;

/// Periods offered (hours, label) as upstream PingChart.vue; 0 = "Recent", the raw beats held in memory.
const PERIODS: &[(u32, &str)] = &[
    (0, "recent"),
    (3, "3h"),
    (6, "6h"),
    (24, "24h"),
    (168, "1w"),
];

/// One chart point per raw beat (upstream's "recent" mode).
pub fn recent_points(beats: &[Heartbeat]) -> Vec<ChartPoint> {
    beats
        .iter()
        .map(|b| ChartPoint {
            timestamp: b.time.timestamp(),
            up: i32::from(b.status == Status::Up),
            down: i32::from(b.status == Status::Down),
            maintenance: i32::from(b.status == Status::Maintenance),
            ping: b.ping,
            ping_min: None,
            ping_max: None,
        })
        .collect()
}

/// Hover text of one point: time, average and (for aggregated buckets) min/max ping, and its state.
fn point_title(p: &ChartPoint) -> String {
    let time = chrono::DateTime::from_timestamp(p.timestamp, 0)
        .map(|d| fmt_datetime(&d))
        .unwrap_or_default();
    let mut out = format!("{time}\n{}", fmt_ping(p.ping));
    if let (Some(lo), Some(hi)) = (p.ping_min, p.ping_max) {
        out.push_str(&format!(
            " ({} – {})",
            fmt_ping(Some(lo)),
            fmt_ping(Some(hi))
        ));
    }
    if p.down > 0 {
        out.push_str(&format!("\n{}", t("Down")));
    } else if p.maintenance > 0 {
        out.push_str(&format!("\n{}", t("statusMaintenance")));
    }
    out
}

#[derive(Debug, Default, PartialEq)]
pub struct Geometry {
    /// SVG path of the average ping line.
    pub line: String,
    /// Closed path of the min..max band.
    pub band: String,
    /// Y axis top value in ms.
    pub max: f64,
    /// (x, width) of buckets with down beats.
    pub down: Vec<(f64, f64)>,
    /// (x, width) of buckets with maintenance beats.
    pub maint: Vec<(f64, f64)>,
    /// Isolated points (no neighbour with a ping), drawn as dots.
    pub dots: Vec<(f64, f64)>,
    /// (x, width) of the hover area of every point, in input order.
    pub hits: Vec<(f64, f64)>,
}

/// Round the y-axis top up to a "nice" number.
fn nice_max(v: f64) -> f64 {
    if v <= 0.0 {
        return 100.0;
    }
    let mag = 10f64.powf(v.log10().floor());
    [1.0, 2.0, 2.5, 5.0, 10.0]
        .iter()
        .map(|m| m * mag)
        .find(|c| *c >= v)
        .unwrap_or(10.0 * mag)
}

/// Map chart points (sorted by time) onto the plot area.
pub fn geometry(points: &[ChartPoint], from: i64, to: i64) -> Geometry {
    let span = (to - from).max(1) as f64;
    let pw = W - PAD_L;
    let ph = H - PAD_B - PAD_T;
    let max = nice_max(
        points
            .iter()
            .filter_map(|p| p.ping_max.or(p.ping))
            .fold(0.0, f64::max),
    );
    let x = |ts: i64| PAD_L + ((ts - from) as f64 / span) * pw;
    let y = |v: f64| PAD_T + ph - (v / max).min(1.0) * ph;
    let bucket_w = if points.len() > 1 {
        (pw / points.len() as f64).max(1.0)
    } else {
        pw
    };

    // Consecutive points with a ping form one segment; a missing ping (gap) starts a new one.
    let mut segments: Vec<Vec<(f64, f64, f64, f64)>> = vec![vec![]];
    let mut g = Geometry {
        max,
        ..Default::default()
    };
    for p in points {
        let px = x(p.timestamp);
        match p.ping {
            Some(v) => {
                if let Some(seg) = segments.last_mut() {
                    seg.push((
                        px,
                        y(v),
                        y(p.ping_max.unwrap_or(v)),
                        y(p.ping_min.unwrap_or(v)),
                    ));
                }
            }
            None => {
                if segments.last().is_some_and(|s| !s.is_empty()) {
                    segments.push(vec![]);
                }
            }
        }
        let left = (px - bucket_w / 2.0).max(PAD_L);
        g.hits.push((left, (px + bucket_w / 2.0).min(W) - left));
        if p.down > 0 {
            g.down.push((px, bucket_w));
        } else if p.maintenance > 0 {
            g.maint.push((px, bucket_w));
        }
    }
    let (mut line, mut band) = (Vec::new(), Vec::new());
    for seg in segments.iter().filter(|s| !s.is_empty()) {
        if let [(px, py, _, _)] = seg.as_slice() {
            // A lone point has no line to draw: show it as a dot.
            g.dots.push((*px, *py));
            continue;
        }
        let pts: Vec<String> = seg
            .iter()
            .map(|(a, b, _, _)| format!("{a:.1},{b:.1}"))
            .collect();
        line.push(format!("M{}", pts.join(" L")));
        let outline: Vec<String> = seg
            .iter()
            .map(|(a, _, hi, _)| (a, hi))
            .chain(seg.iter().rev().map(|(a, _, _, lo)| (a, lo)))
            .map(|(a, b)| format!("{a:.1},{b:.1}"))
            .collect();
        band.push(format!("M{}Z", outline.join(" L")));
    }
    g.line = line.join(" ");
    g.band = band.join(" ");
    g
}

/// Axis label in the display timezone: "HH:MM", or "MM-DD HH:MM" for periods over a day.
fn tick_label(ts: i64, hours: u32) -> String {
    let Some(d) = chrono::DateTime::from_timestamp(ts, 0) else {
        return String::new();
    };
    let full = crate::components::format::fmt_iso(&d); // "YYYY-MM-DD HH:MM:SS"
    let range = if hours > 24 { 5..16 } else { 11..16 };
    full.get(range).unwrap_or_default().to_string()
}

#[component]
pub fn PingChart(monitor_id: i64) -> impl IntoView {
    let s = state::app();
    // Upstream opens on "Recent".
    let hours = RwSignal::new(0u32);
    let data = LocalResource::new(move || {
        let h = hours.get();
        async move {
            if h == 0 {
                return Ok(Vec::new());
            }
            api::get::<Vec<ChartPoint>>(&format!("/api/monitors/{monitor_id}/chart?hours={h}"))
                .await
        }
    });

    let chart = move || {
        let h = hours.get();
        data.get().map(|r| match r {
            Err(e) => view! { <div class="text-danger">{e}</div> }.into_any(),
            Ok(mut pts) => {
                if h == 0 {
                    pts = s
                        .heartbeats
                        .with(|b| b.get(&monitor_id).map(|b| recent_points(b)).unwrap_or_default());
                }
                pts.sort_by_key(|p| p.timestamp);
                let (from, to) = if h == 0 {
                    let first = pts.first().map(|p| p.timestamp).unwrap_or_default();
                    (first, pts.last().map(|p| p.timestamp).unwrap_or(first + 1))
                } else {
                    let to = chrono::Utc::now().timestamp();
                    (to - i64::from(h) * 3600, to)
                };
                let g = geometry(&pts, from, to);
                let ph = H - PAD_B - PAD_T;
                // The SVG stretches to the width (preserveAspectRatio="none"), so text and dots sit in an
                // HTML layer on top, placed in percent, and keep their shape at any size.
                let at = |x: f64, y: f64| format!("left:{:.3}%;top:{:.3}%", x / W * 100.0, y / H * 100.0);
                let grid = (0..=4).map(|i| {
                    let y = PAD_T + ph - ph * f64::from(i) / 4.0;
                    view! { <line x1=PAD_L x2=W y1=y y2=y class="grid"/> }
                }).collect::<Vec<_>>();
                let ylabels = (0..=4).map(|i| {
                    let v = g.max * f64::from(i) / 4.0;
                    let y = PAD_T + ph - ph * f64::from(i) / 4.0;
                    view! { <span class="axis y" style=at(PAD_L - 6.0, y)>{format!("{v:.0}")}</span> }
                }).collect::<Vec<_>>();
                let xlabels = (0..=5).map(|i| {
                    let ts = from + (to - from) * i / 5;
                    let x = PAD_L + (W - PAD_L) * i as f64 / 5.0;
                    view! { <span class="axis x" style=at(x, H)>{tick_label(ts, h)}</span> }
                }).collect::<Vec<_>>();
                let dots = g.dots.iter().map(|(x, y)| view! { <span class="dot" style=at(*x, *y)></span> }).collect::<Vec<_>>();
                view! {
                    <div class="ping-plot">
                    <svg class="ping-chart" viewBox=format!("0 0 {W} {H}") preserveAspectRatio="none" role="img"
                        aria-label=t("respTime")>
                        {g.down.iter().map(|(x, w)| view! { <rect x=*x y=PAD_T width=*w height=ph class="bar-down"/> }).collect::<Vec<_>>()}
                        {g.maint.iter().map(|(x, w)| view! { <rect x=*x y=PAD_T width=*w height=ph class="bar-maint"/> }).collect::<Vec<_>>()}
                        {grid}
                        <path d=g.band.clone() class="band"/>
                        <path d=g.line.clone() class="line"/>
                        // Per-point hover areas; the native <title> tooltip shows the values.
                        {g.hits.iter().zip(&pts).map(|((x, w), p)| view! {
                            <rect x=*x y=PAD_T width=*w height=ph class="hit"><title>{point_title(p)}</title></rect>
                        }).collect::<Vec<_>>()}
                    </svg>
                    {ylabels}
                    {xlabels}
                    {dots}
                    </div>
                    {pts.is_empty().then(|| view! { <div class="chart-empty">{t("No data")}</div> })}
                }
                .into_any()
            }
        })
    };

    view! {
        <div class="ping-chart-wrap">
            <div class="chart-head">
                <span class="text-muted">{move || t("respTime")}</span>
                <div class="btn-group">
                    {PERIODS.iter().map(|(h, label)| {
                        let h = *h;
                        view! {
                            <button type="button" class="btn btn-sm" class:btn-primary=move || hours.get() == h
                                class:btn-outline=move || hours.get() != h on:click=move |_| hours.set(h)>
                                {move || if h == 0 { t(label) } else { (*label).to_string() }}
                            </button>
                        }
                    }).collect::<Vec<_>>()}
                </div>
            </div>
            {chart}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_beats_become_points() {
        let beat = |status, ping| Heartbeat {
            status,
            ping,
            ..Default::default()
        };
        let p = recent_points(&[beat(Status::Up, Some(12.0)), beat(Status::Down, None)]);
        assert_eq!((p[0].up, p[0].down, p[0].ping), (1, 0, Some(12.0)));
        assert_eq!((p[1].up, p[1].down, p[1].ping), (0, 1, None));
    }

    #[test]
    fn nice_axis() {
        assert_eq!(nice_max(0.0), 100.0);
        assert_eq!(nice_max(87.0), 100.0);
        assert_eq!(nice_max(120.0), 200.0);
        assert_eq!(nice_max(240.0), 250.0);
    }

    #[test]
    fn geometry_breaks_line_on_gaps() {
        let p = |ts, ping: Option<f64>, down| ChartPoint {
            timestamp: ts,
            ping,
            down,
            ..Default::default()
        };
        let g = geometry(
            &[p(0, Some(50.0), 0), p(10, None, 1), p(20, Some(100.0), 0)],
            0,
            20,
        );
        assert_eq!(g.max, 100.0);
        assert_eq!(g.down.len(), 1);
        // Both pinged points are isolated by the gap, so they become dots, not lines.
        assert!(g.line.is_empty());
        assert_eq!(g.dots.len(), 2);
        let g = geometry(
            &[
                p(0, Some(50.0), 0),
                p(5, Some(60.0), 0),
                p(10, None, 0),
                p(20, Some(100.0), 0),
            ],
            0,
            20,
        );
        assert_eq!(g.hits.len(), 4);
        assert!(g.hits.iter().all(|(x, w)| *x >= PAD_L && x + w <= W));
        assert!(g.line.starts_with(&format!("M{PAD_L:.1},")));
        assert_eq!(g.line.matches('M').count(), 1);
        assert_eq!(g.band.matches('Z').count(), 1);
        assert_eq!(g.dots.len(), 1);
    }
}
