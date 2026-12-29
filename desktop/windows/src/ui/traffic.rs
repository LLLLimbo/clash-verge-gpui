use std::{cell::Cell, rc::Rc};

use chrono::Local;
use clash_verge_app::{Snapshot, Traffic};
use gpui::{
    Bounds, Context, Div, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, PathBuilder, Pixels,
    StatefulInteractiveElement as _, Styled as _, Window, canvas, point, prelude::FluentBuilder as _, px, rgb,
};
use gpui_component::tooltip::Tooltip;

use super::{
    Workspace,
    navigation::set_layout,
    style::{Palette, bytes, column, icon, label, row, strong},
};

fn number(value: u64) -> (String, String) {
    let text = bytes(value);
    let (amount, unit) = text.split_once(' ').expect("formatted size");
    (amount.to_owned(), unit.to_owned())
}

#[derive(Clone, Copy, Default)]
enum Range {
    One,
    Five,
    #[default]
    Ten,
}

impl Range {
    const fn next(self) -> Self {
        match self {
            Self::One => Self::Five,
            Self::Five => Self::Ten,
            Self::Ten => Self::One,
        }
    }

    const fn seconds(self) -> usize {
        match self {
            Self::One => 60,
            Self::Five => 300,
            Self::Ten => Traffic::HISTORY_SECONDS,
        }
    }

    const fn pattern(self) -> &'static str {
        match self {
            Self::One => "%M:%S",
            _ => "%H:%M",
        }
    }
}

#[derive(Default)]
pub(super) struct Chart {
    range: Range,
    cursor: Option<f32>,
}

struct Plot {
    end: u64,
    up: Vec<u64>,
    down: Vec<u64>,
    peak: u64,
}

impl Plot {
    fn new(state: &Snapshot, seconds: usize) -> Self {
        let mut up = vec![0; seconds + 1];
        let mut down = vec![0; seconds + 1];
        let end = state
            .traffic
            .back()
            .map_or_else(|| Local::now().timestamp() as u64, |r| r.time);
        let mut peak = 0;
        for sample in state.traffic.iter() {
            let Some(age) = end.checked_sub(sample.time).filter(|&age| age <= seconds as u64) else {
                continue;
            };
            let index = seconds - age as usize;
            up[index] = sample.up;
            down[index] = sample.down;
            peak = peak.max(sample.up).max(sample.down);
        }
        Self {
            end,
            up,
            down,
            peak: peak.saturating_add(peak / 10).max(1024),
        }
    }
}

fn series(
    bounds: Bounds<Pixels>,
    values: &[u64],
    peak: u64,
    color: Hsla,
    smooth: bool,
    fill: bool,
    window: &mut Window,
) {
    let mut line = PathBuilder::stroke(px(2.));
    let mut area = PathBuilder::fill();
    let delta = bounds.size.width / ((values.len() - 1) as f32);
    let mut previous = bounds.bottom();
    for (i, &sample) in values.iter().enumerate() {
        if i > 0 && i + 1 < values.len() && values[i - 1] == sample && values[i + 1] == sample {
            continue;
        }
        let x = bounds.left() + delta * (i as f32);
        let y = bounds.bottom() - bounds.size.height * (sample as f32 / peak as f32);
        let next = point(x, y);
        if i == 0 {
            line.move_to(next);
            area.move_to(bounds.bottom_left());
            area.line_to(next);
        } else if smooth {
            let a = point(x - delta * 0.5, previous);
            let b = point(x - delta * 0.5, y);
            line.cubic_bezier_to(next, a, b);
            area.cubic_bezier_to(next, a, b);
        } else {
            line.line_to(next);
            area.line_to(next);
        }
        previous = y;
    }
    if fill {
        area.line_to(bounds.bottom_right());
        area.close();
        if let Ok(path) = area.build() {
            window.paint_path(path, color.opacity(0.18));
        }
    }
    if let Ok(path) = line.build() {
        window.paint_path(path, color);
    }
}

fn graph(plot: Plot, smooth: bool, p: Palette, mini: bool, selected: Option<usize>) -> impl IntoElement + use<> {
    let Plot { up, down, peak, .. } = plot;
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let steps = if mini { 2 } else { 4 };
            let mut grid = PathBuilder::stroke(px(1.));
            for i in 0..=steps {
                let y = bounds.bottom() - bounds.size.height * (i as f32 / steps as f32);
                grid.move_to(point(bounds.left(), y));
                grid.line_to(point(bounds.right(), y));
            }
            if let Ok(grid) = grid.build() {
                window.paint_path(grid, p.text.opacity(0.1));
            }
            series(bounds, &up, peak, p.secondary, smooth, !mini, window);
            series(bounds, &down, peak, p.blue, smooth, !mini, window);
            if let Some(i) = selected {
                let x = bounds.left() + bounds.size.width * (i as f32 / (up.len() - 1) as f32);
                let line = Bounds::new(point(x, bounds.top()), gpui::size(px(1.), bounds.size.height));
                window.paint_quad(gpui::fill(line, p.text.opacity(0.35)));
                for (value, color) in [(up[i], p.secondary), (down[i], p.blue)] {
                    let y = bounds.bottom() - bounds.size.height * (value as f32 / peak as f32);
                    let dot = Bounds::new(point(x - px(3.), y - px(3.)), gpui::size(px(6.), px(6.)));
                    window.paint_quad(gpui::fill(dot, color).corner_radii(px(3.)));
                }
            }
        },
    )
    .w_full()
    .h_full()
}

pub(super) fn sidebar(state: &Snapshot, p: Palette) -> Div {
    let rates = state.traffic.back().copied().unwrap_or_default();
    let stat = |glyph, title: &'static str, color: Hsla, value, is_rate| {
        let (num, mut unit) = number(value);
        if is_rate {
            unit.push_str("/s");
        }
        row()
            .id(title)
            .w_full()
            .h(px(24.))
            .flex_shrink_0()
            .tooltip(move |w, cx| Tooltip::new(title).build(w, cx))
            .child(icon(
                glyph,
                16.,
                if is_rate && value == 0 {
                    p.text.opacity(0.28)
                } else {
                    color
                },
            ))
            .child(label(num, 16., color).flex_1().text_center())
            .child(label(unit, 12., rgb(0x9e9e9e).into()).w(px(32.)).text_right())
    };
    column()
        .flex_shrink_0()
        .px(px(20.))
        .gap(px(6.))
        .when(state.layout.graph, |area| {
            area.child(
                row()
                    .id("mini-graph")
                    .h(px(60.))
                    .flex_shrink_0()
                    .py(px(4.))
                    .cursor_pointer()
                    .tooltip(|w, cx| Tooltip::new("切换曲线样式").build(w, cx))
                    .on_click(|_, _, cx| set_layout(cx, |s| s.smooth = !s.smooth))
                    .child(graph(Plot::new(state, 30), state.layout.smooth, p, true, None)),
            )
        })
        .child(stat("arrow-up", "上传速度", p.secondary, rates.up, true))
        .child(stat("arrow-down", "下载速度", p.blue, rates.down, true))
        .when(state.layout.memory, |area| {
            area.child(stat("memory", "内核占用", p.text, state.memory, false))
        })
}

fn metric(text: &'static str, glyph: &'static str, num: String, unit: String, color: Hsla, p: Palette) -> Div {
    row()
        .flex_1()
        .min_w_0()
        .gap(px(8.))
        .h(px(62.))
        .px(px(10.))
        .rounded(px(8.))
        .border_1()
        .border_color(color.opacity(0.18))
        .bg(color.opacity(0.055))
        .child(
            row()
                .size(px(32.))
                .flex_shrink_0()
                .rounded_full()
                .justify_center()
                .bg(color.opacity(0.11))
                .child(icon(glyph, 19., color)),
        )
        .child(
            column().min_w_0().flex_1().child(label(text, 12., p.muted)).child(
                row()
                    .gap(px(4.))
                    .child(strong(num, 16., p.text).truncate())
                    .child(label(unit, 12., p.muted)),
            ),
        )
}

impl Chart {
    pub(super) const fn clear_hover(&mut self) {
        self.cursor = None;
    }

    fn plot(&self, state: &Snapshot, wide: bool, p: Palette, cx: &Context<Workspace>) -> impl IntoElement + use<> {
        let range = self.range;
        let seconds = range.seconds();
        let plot = Plot::new(state, seconds);
        let peak = plot.peak;
        let end = plot.end;
        let ticks: usize = match range {
            Range::Ten if wide => 8,
            _ => 6,
        };
        let bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let read = Rc::clone(&bounds);
        let selected = self.cursor.map(|position| (position * seconds as f32).round() as usize);
        let tip = selected.and_then(|index| {
            let time = end.saturating_sub((seconds - index) as u64);
            let sample = state.traffic.iter().rev().find(|s| s.time == time)?;
            let at = index as f32 / seconds as f32;
            Some(
                column()
                    .absolute()
                    .top(px(0.))
                    .when(at <= 0.5, |v| v.left(gpui::relative(at)).ml(px(8.)))
                    .when(at > 0.5, |v| v.right(gpui::relative(1. - at)).mr(px(8.)))
                    .px(px(9.))
                    .py(px(5.))
                    .bg(p.surface)
                    .border_1()
                    .border_color(p.border)
                    .rounded(px(6.))
                    .shadow_sm()
                    .child(strong(super::home::date(Some(time), "%H:%M:%S"), 11., p.text))
                    .child(label(format!("上传  {}/s", bytes(sample.up)), 11., p.secondary))
                    .child(label(format!("下载  {}/s", bytes(sample.down)), 11., p.blue)),
            )
        });
        let area = row()
            .flex_1()
            .min_w_0()
            .h_full()
            .py(px(6.))
            .relative()
            .on_children_prepainted(move |items, _, _| {
                if let Some(b) = items.first() {
                    bounds.set(*b);
                }
            })
            .id("traffic-plot")
            .on_mouse_move(cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                let b = read.get();
                if b.size.width > px(0.) {
                    let point = ((event.position.x - b.left()) / b.size.width).clamp(0., 1.);
                    this.chart.cursor = Some(point);
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !hovered {
                    this.chart.clear_hover();
                    cx.notify();
                }
            }))
            .child(graph(plot, state.layout.smooth, p, false, selected))
            .children(tip);
        column()
            .id("graph")
            .w_full()
            .h(px(132.))
            .flex_shrink_0()
            .px(px(8.))
            .py(px(5.))
            .bg(p.text.opacity(if p.dark { 0.10 } else { 0.025 }))
            .border_1()
            .border_color(p.text.opacity(0.12))
            .rounded(px(8.))
            .cursor_pointer()
            .on_click(|_, _, cx| set_layout(cx, |s| s.smooth = !s.smooth))
            .child(
                row()
                    .justify_between()
                    .px(px(5.))
                    .child(
                        row()
                            .id("traffic-range")
                            .rounded(px(4.))
                            .px(px(5.))
                            .bg(p.text.opacity(0.05))
                            .hover(move |s| s.bg(p.blue.opacity(0.12)))
                            .tooltip(|window, cx| Tooltip::new("切换时间范围").build(window, cx))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.chart.range = range.next();
                                this.chart.clear_hover();
                                cx.notify();
                            }))
                            .child(strong(format!("{} 分钟", seconds / 60), 11., p.muted)),
                    )
                    .child(
                        row()
                            .gap(px(10.))
                            .child(strong("上传", 11., p.secondary))
                            .child(strong("下载", 11., p.blue)),
                    )
                    .child(label(
                        if state.layout.smooth { "平滑曲线" } else { "折线" },
                        10.,
                        p.muted,
                    )),
            )
            .child(
                row()
                    .min_h_0()
                    .flex_1()
                    .gap(px(5.))
                    .child(
                        column()
                            .h_full()
                            .justify_between()
                            .w(px(48.))
                            .children((0..=4).rev().map(|n| {
                                label(bytes(peak.saturating_mul(n) / 4).replace(' ', ""), 10., p.muted)
                                    .text_right()
                                    .line_height(px(13.))
                            })),
                    )
                    .child(area),
            )
            .child(row().justify_between().pl(px(40.)).children((0..ticks).map(|i| {
                let time = end.saturating_sub((seconds - i * seconds / (ticks - 1)) as u64);
                label(super::home::date(Some(time), range.pattern()), 10., p.muted).line_height(px(13.))
            })))
    }

    pub(super) fn stats(&self, state: &Snapshot, wide: bool, p: Palette, cx: &Context<Workspace>) -> Div {
        let rates = state.traffic.back().copied().unwrap_or_default();
        let value = |title, glyph, total, rate, color| {
            let (num, mut unit) = number(total);
            if rate {
                unit.push_str("/s");
            }
            metric(title, glyph, num, unit, color, p)
        };
        let metrics = [
            value("上传速度", "arrow-up", rates.up, true, p.secondary),
            value("下载速度", "arrow-down", rates.down, true, p.blue),
            metric(
                "活跃连接",
                "link",
                state.connection_count.to_string(),
                String::new(),
                p.green,
                p,
            ),
            value("上传量", "cloud-up", state.upload, false, p.secondary),
            value("下载量", "cloud-download", state.download, false, p.blue),
            value("内核占用", "memory", state.memory, false, p.danger),
        ];
        let mut rows = Vec::new();
        let mut items = metrics.into_iter();
        let count = if wide { 3 } else { 2 };
        while items.len() > 0 {
            rows.push(row().w_full().gap(px(8.)).children(items.by_ref().take(count)));
        }
        column()
            .gap(px(8.))
            .w_full()
            .when(state.layout.graph, |outer| outer.child(self.plot(state, wide, p, cx)))
            .children(rows)
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::VecDeque, sync::Arc};

    use super::*;

    #[test]
    fn short_plots_exclude_earlier_peaks_and_preserve_time_gaps() {
        let sample = |time, up| Traffic {
            time,
            up,
            ..Traffic::default()
        };
        let state = Snapshot {
            traffic: Arc::new(VecDeque::from([sample(1, 9000), sample(541, 700), sample(601, 16)])),
            ..Snapshot::default()
        };
        let one = Plot::new(&state, Range::One.seconds());
        assert_eq!((one.up[0], one.up[59], one.up[60]), (700, 0, 16));
        assert_eq!(one.peak, 1024);
        assert_eq!(Plot::new(&state, Range::Ten.seconds()).up[0], 9000);
    }
}
