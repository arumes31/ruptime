//! Response-time chart drawn as inline SVG (no JS chart library). Data: GET /api/monitors/:id/chart?hours=N.
use leptos::prelude::*;
use ruptime_core::ChartPoint;

use super::format::fmt_datetime;
use crate::api;
use crate::i18n::t;

const W: f64 = 800.0;
const H: f64 = 220.0;
const PAD_L: f64 = 48.0;
const PAD_B: f64 = 22.0;
const PAD_T: f64 = 8.0;

/// Periods offered (hours, label) as upstream PingChart.vue.
const PERIODS: &[(u32, &str)] = &[(3, "3h"), (6, "6h"), (24, "24h"), (168, "1w")];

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
    let full = fmt_datetime(&d); // "YYYY-MM-DD HH:MM:SS"
    let range = if hours > 24 { 5..16 } else { 11..16 };
    full.get(range).unwrap_or_default().to_string()
}

#[component]
pub fn PingChart(monitor_id: i64) -> impl IntoView {
    let hours = RwSignal::new(24u32);
    let data = LocalResource::new(move || {
        let h = hours.get();
        async move {
            api::get::<Vec<ChartPoint>>(&format!("/api/monitors/{monitor_id}/chart?hours={h}"))
                .await
        }
    });

    let chart = move || {
        let h = hours.get();
        data.get().map(|r| match r {
            Err(e) => view! { <div class="text-danger">{e}</div> }.into_any(),
            Ok(mut pts) => {
                pts.sort_by_key(|p| p.timestamp);
                let to = chrono::Utc::now().timestamp();
                let from = to - i64::from(h) * 3600;
                let g = geometry(&pts, from, to);
                let ph = H - PAD_B - PAD_T;
                let yticks = (0..=4).map(|i| {
                    let v = g.max * f64::from(i) / 4.0;
                    let y = PAD_T + ph - ph * f64::from(i) / 4.0;
                    view! {
                        <line x1=PAD_L x2=W y1=y y2=y class="grid"/>
                        <text x=PAD_L - 6.0 y=y + 4.0 text-anchor="end" class="axis">{format!("{v:.0}")}</text>
                    }
                }).collect::<Vec<_>>();
                let xticks = (0..=5).map(|i| {
                    let ts = from + (to - from) * i / 5;
                    let x = PAD_L + (W - PAD_L) * i as f64 / 5.0;
                    view! { <text x=x y=H - 4.0 text-anchor="middle" class="axis">{tick_label(ts, h)}</text> }
                }).collect::<Vec<_>>();
                view! {
                    <svg class="ping-chart" viewBox=format!("0 0 {W} {H}") preserveAspectRatio="none" role="img"
                        aria-label=t("respTime")>
                        {g.down.iter().map(|(x, w)| view! { <rect x=*x y=PAD_T width=*w height=ph class="bar-down"/> }).collect::<Vec<_>>()}
                        {g.maint.iter().map(|(x, w)| view! { <rect x=*x y=PAD_T width=*w height=ph class="bar-maint"/> }).collect::<Vec<_>>()}
                        {yticks}
                        {xticks}
                        <path d=g.band.clone() class="band"/>
                        <path d=g.line.clone() class="line"/>
                        {g.dots.iter().map(|(x, y)| view! { <circle cx=*x cy=*y r="3" class="dot"/> }).collect::<Vec<_>>()}
                    </svg>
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
                                class:btn-outline=move || hours.get() != h on:click=move |_| hours.set(h)>{*label}</button>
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
        assert!(g.line.starts_with(&format!("M{PAD_L:.1},")));
        assert_eq!(g.line.matches('M').count(), 1);
        assert_eq!(g.band.matches('Z').count(), 1);
        assert_eq!(g.dots.len(), 1);
    }
}
