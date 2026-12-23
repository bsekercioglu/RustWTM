//! Persistent observed system moments, contributors and nearby engine events.
use eframe::egui::{self, RichText, Ui};
use wtm_core::control::ProcessRef;
use wtm_core::incidents::Replay;
#[derive(Default)]
pub struct View {
    task: crate::background::Task<Replay>,
    /// Service generation and whether that connection is still active.
    connection: (u64, bool),
    /// The range the running fetch asked for.
    fetching: Option<u32>,
    frames: Option<Result<Replay, String>>,
    hours: u32,
    selected: usize,
    metric: u8,
    export: Option<String>,
}
impl View {
    pub fn show(&mut self, ui: &mut Ui, data: &crate::backend::Data) -> Option<ProcessRef> {
        if self.hours == 0 {
            self.hours = 24;
        }
        let connection = (
            data.service_session,
            matches!(data.mode, crate::backend::Mode::Service { .. }),
        );
        if self.connection != connection {
            self.connection = connection;
            self.fetching = None;
            self.frames = None;
            self.selected = 0;
            self.export = None;
        }
        // A reply for a range no longer chosen is dropped; the chosen
        // range is then fetched.
        if let Some(result) = self
            .task
            .poll()
            .filter(|_| self.fetching == Some(self.hours))
        {
            self.selected = result
                .as_ref()
                .map_or(0, |v| v.frames.len().saturating_sub(1));
            self.frames = Some(result);
        }
        ui.horizontal_wrapped(|ui| {
            for hours in [1, 24, 168] {
                if crate::theme::choice(ui, &mut self.hours, hours, crate::i18n::period(hours))
                    .clicked()
                {
                    self.frames = None;
                }
            }
            if ui
                .add_enabled(
                    !self.task.busy(),
                    egui::Button::new(crate::i18n::tr("Refresh recorded history")),
                )
                .clicked()
            {
                self.frames = None;
            }
            if self.task.busy() {
                ui.spinner();
            }
        });
        if self.frames.is_none() && !self.task.busy() {
            let hours = self.hours;
            self.fetching = Some(hours);
            self.task.start(ui.ctx(), move || {
                let mut client =
                    wtm_ipc::Client::connect_to(wtm_ipc::PIPE_NAME).map_err(|e| e.to_string())?;
                match client
                    .call(&wtm_ipc::Request::Incidents { hours })
                    .map_err(|e| e.to_string())?
                {
                    wtm_ipc::Response::Incidents(frames) => Ok(frames),
                    wtm_ipc::Response::Error(e) => Err(e),
                    _ => Err("Incident history requires an updated RustWTM service".into()),
                }
            });
        }
        ui.weak(crate::i18n::tr("Recorded by the service every five seconds. At most 21 contributors per moment; missing intervals are not activity."));
        let mut reveal = None;
        if let Some(result) = &self.frames {
            match result {
                Err(e) => {
                    crate::theme::colored(ui, crate::theme::warn(), e);
                }
                Ok(replay) if replay.frames.is_empty() => {
                    ui.weak(crate::i18n::tr("No recorded moments in this range."));
                }
                Ok(replay) => {
                    let frames = &replay.frames;
                    if replay.actions_truncated {
                        ui.weak(crate::i18n::tr(
                            "Only the latest 512 action markers in this range are included.",
                        ));
                    }
                    let start = frames[0].at;
                    // Recorded moments are this far apart in a long range.
                    let expected = u64::from(self.hours) * 3_600_000 / 600;
                    let end = frames[frames.len() - 1].at.saturating_add(expected);
                    let crashes: Vec<_> = data
                        .crashes
                        .items
                        .iter()
                        .filter(|c| (start..=end).contains(&c.unix_ms))
                        .collect();
                    ui.horizontal_wrapped(|ui| {
                        for (metric, label) in [
                            (0, "CPU"),
                            (1, "Memory"),
                            (2, "GPU"),
                            (3, "Disk I/O"),
                            (4, "Network"),
                        ] {
                            crate::theme::choice(
                                ui,
                                &mut self.metric,
                                metric,
                                crate::i18n::tr(label),
                            );
                        }
                    });
                    let metric = self.metric;
                    let color = match metric {
                        1 => crate::theme::memory(),
                        2 => crate::theme::gpu(),
                        3 => crate::theme::disk_read(),
                        4 => crate::theme::net_rx(),
                        _ => crate::theme::cpu(),
                    };
                    let percent = metric == 0 || metric == 2;
                    let mut segments = Vec::new();
                    let mut points = Vec::new();
                    let mut last = None;
                    for f in frames {
                        if last.is_some_and(|at: u64| {
                            f.at <= at || f.at.saturating_sub(at) > expected.max(5000) * 3
                        }) && !points.is_empty()
                        {
                            segments.push(std::mem::take(&mut points));
                        }
                        let value = match metric {
                            1 => f.memory as f64,
                            2 => f64::from(clean_pct(f.gpu)),
                            3 => clean_rate(f.io),
                            4 => clean_rate(f.network),
                            _ => f64::from(clean_pct(f.cpu)),
                        };
                        points.push([f.at.saturating_sub(start) as f64 / 1000.0, value]);
                        last = Some(f.at);
                    }
                    if !points.is_empty() {
                        segments.push(points);
                    }
                    let marker_accent = crate::theme::accent(ui.ctx());
                    let plot = egui_plot::Plot::new("recorded-incident-history")
                        .height(220.0)
                        .show_background(false)
                        .grid_color(ui.visuals().weak_text_color().gamma_multiply(0.20))
                        .allow_drag(false)
                        .allow_scroll(false)
                        .allow_zoom(false)
                        .allow_boxed_zoom(false)
                        .y_axis_min_width(64.0)
                        .x_axis_formatter(|mark, _| clock(start, mark.value))
                        .y_axis_formatter(|mark, _| {
                            if percent {
                                crate::i18n::percent(format!("{:.0}", mark.value))
                            } else if metric == 1 {
                                crate::i18n::bytes(mark.value.max(0.0))
                            } else {
                                format!("{}/s", crate::i18n::bytes(mark.value.max(0.0)))
                            }
                        })
                        .include_y(0.0)
                        .include_y(if percent { 100.0 } else { 0.0 })
                        .show(ui, |plot| {
                            for (n, points) in segments.into_iter().enumerate() {
                                plot.line(
                                    egui_plot::Line::new(format!("{n}"), points)
                                        .color(color)
                                        .width(1.6)
                                        .fill(0.0),
                                );
                            }
                            for c in &crashes {
                                plot.vline(
                                    egui_plot::VLine::new(
                                        c.name.as_str(),
                                        c.unix_ms.saturating_sub(start) as f64 / 1000.0,
                                    )
                                    .color(crash_color(c).gamma_multiply(0.5))
                                    .allow_hover(false),
                                );
                            }
                            if let Some(f) = frames.get(self.selected) {
                                plot.vline(
                                    egui_plot::VLine::new(
                                        "Selected moment",
                                        f.at.saturating_sub(start) as f64 / 1000.0,
                                    )
                                    .color(marker_accent),
                                );
                            }
                            plot.pointer_coordinate()
                        });
                    if plot.response.clicked()
                        && let Some(point) = plot.inner
                    {
                        let at = start.saturating_add((point.x.max(0.0) * 1000.0) as u64);
                        self.selected = nearest(frames, at);
                    }
                    if let Some(error) = &data.crashes.error {
                        crate::theme::colored(
                            ui,
                            crate::theme::warn(),
                            crate::i18n::format(
                                "Windows crash records could not be read: {0}",
                                std::slice::from_ref(error),
                            ),
                        );
                    } else {
                        ui.add_enabled_ui(!crashes.is_empty(), |ui| {
                            ui.menu_button(
                                crate::i18n::format(
                                    "Crashes and hangs in this range ({0})",
                                    &[crashes.len().to_string()],
                                ),
                                |ui| {
                                    egui::ScrollArea::vertical()
                                        .max_height(320.0)
                                        .show(ui, |ui| {
                                            for c in crashes.iter().rev() {
                                                let label = crash_line(c);
                                                if ui
                                                    .add(egui::Button::new(&label).truncate())
                                                    .on_hover_text(&label)
                                                    .clicked()
                                                {
                                                    self.selected = nearest(frames, c.unix_ms);
                                                    ui.close();
                                                }
                                            }
                                        });
                                },
                            );
                        });
                    }
                    ui.add(
                        egui::Slider::new(&mut self.selected, 0..=frames.len().saturating_sub(1))
                            .text(crate::i18n::tr("Recorded moment")),
                    );
                    if let Some(f) = frames.get(self.selected) {
                        crate::theme::card(ui, crate::i18n::tr("Observed activity"), |ui| {
                            let stamp = chrono::DateTime::from_timestamp_millis(f.at as i64)
                                .map_or_else(
                                    || f.at.to_string(),
                                    |t| {
                                        t.with_timezone(&chrono::Local)
                                            .format("%Y-%m-%d %H:%M:%S")
                                            .to_string()
                                    },
                                );
                            ui.strong(stamp);
                            ui.label(format!(
                                "CPU {} · RAM {} / {} · GPU {}",
                                crate::i18n::percent(format!("{:.0}", clean_pct(f.cpu))),
                                crate::i18n::bytes(f.memory as f64),
                                crate::i18n::bytes(f.memory_total as f64),
                                crate::i18n::percent(format!("{:.0}", clean_pct(f.gpu)))
                            ));
                            if f.partial {
                                crate::theme::colored(
                                    ui,
                                    crate::theme::warn(),
                                    crate::i18n::tr("Contributor sampling was limited."),
                                );
                            }
                            for p in &f.processes {
                                ui.horizontal_wrapped(|ui| {
                                    let name = ui
                                        .label(RichText::new(&p.target.name).strong())
                                        .interact(egui::Sense::click());
                                    ui.weak(format!(
                                        "PID {} · CPU {} · {}",
                                        p.target.pid,
                                        crate::i18n::percent(format!("{:.1}", clean_pct(p.cpu))),
                                        crate::i18n::bytes(p.memory as f64)
                                    ));
                                    let live = data.snapshot.as_ref().is_some_and(|s| {
                                        s.processes.iter().any(|r| {
                                            r.pid == p.target.pid
                                                && r.create_time == p.target.create_time
                                        })
                                    });
                                    crate::context_actions::menu(
                                        &name,
                                        (
                                            "incident-process",
                                            f.at,
                                            p.target.pid,
                                            p.target.create_time,
                                        ),
                                        |ui| {
                                            crate::context_actions::copy(ui, "PID", || {
                                                p.target.pid.to_string()
                                            });
                                            crate::context_actions::copy(
                                                ui,
                                                crate::i18n::tr("Name"),
                                                || p.target.name.clone(),
                                            );
                                            if live
                                                && crate::context_actions::action(
                                                    ui,
                                                    crate::i18n::tr("Inspect process"),
                                                )
                                            {
                                                reveal = Some(p.target.clone());
                                            }
                                        },
                                    );
                                    if ui
                                        .add_enabled(
                                            live,
                                            egui::Button::new(crate::i18n::tr("Inspect process")),
                                        )
                                        .clicked()
                                    {
                                        reveal = Some(p.target.clone());
                                    }
                                });
                            }
                            ui.separator();
                            // As far as the next recorded moment, so a crash
                            // is only missed where nothing was recorded.
                            let near = expected.max(30_000);
                            let mut near = crashes
                                .iter()
                                .filter(|c| c.unix_ms.abs_diff(f.at) <= near)
                                .peekable();
                            if near.peek().is_some() {
                                ui.strong(crate::i18n::tr("Crashes and hangs near this moment"));
                                for c in near.take(32) {
                                    crate::theme::colored(ui, crash_color(c), crash_line(c));
                                }
                            }
                            ui.strong(crate::i18n::tr("Nearby recorded actions"));
                            let nearby: Vec<_> = replay
                                .actions
                                .iter()
                                .filter(|e| e.at.abs_diff(f.at) <= 30_000)
                                .take(32)
                                .collect();
                            if nearby.is_empty() {
                                ui.weak(crate::i18n::tr(
                                    "No matching recorded actions are available for this moment.",
                                ));
                            }
                            for e in &nearby {
                                ui.label(crate::i18n::message(&e.message).as_ref());
                            }
                            if ui
                                .button(crate::i18n::tr("Review diagnostic snapshot"))
                                .clicked()
                            {
                                self.export=serde_json::to_string_pretty(&serde_json::json!({"moment":f,"available_actions":nearby,"scope":"Observed readings, not a causal diagnosis"})).ok();
                            }
                        });
                    }
                }
            }
        }
        if let Some(text) = self.export.clone() {
            let mut close = false;
            let modal=egui::Modal::new(egui::Id::unique("incident-export"))
        .frame(crate::theme::dialog_frame(ui.ctx()))
        .show(ui.ctx(),|ui|{
   ui.set_max_width(680.0);ui.heading(crate::i18n::tr("Diagnostic snapshot"));ui.weak(crate::i18n::tr("Review before sharing: process names, IDs, resource usage and available event messages are included."));
   egui::ScrollArea::vertical().max_height(320.0).show(ui,|ui|{ui.monospace(&text);});
   ui.horizontal(|ui|{if ui.button(crate::i18n::tr("Copy snapshot")).clicked(){ui.ctx().copy_text(text.clone());}close=ui.button(crate::i18n::tr("Close")).clicked();});
  });
            if close || modal.should_close() {
                self.export = None;
            }
        }
        reveal
    }
}

/// The recorded moment closest to `at`.
fn nearest(frames: &[wtm_core::incidents::Frame], at: u64) -> usize {
    frames
        .iter()
        .enumerate()
        .min_by_key(|(_, f)| f.at.abs_diff(at))
        .map_or(0, |(i, _)| i)
}

fn crash_color(crash: &crate::crashes::Crash) -> egui::Color32 {
    match crash.level() {
        wtm_ipc::EventLevel::Error => crate::theme::bad(),
        _ => crate::theme::warn(),
    }
}

fn crash_line(crash: &crate::crashes::Crash) -> String {
    format!(
        "{} · {}: {}",
        crate::charts::timestamp(crash.unix_ms),
        crash.name,
        crash.text()
    )
}

/// The local time of day `seconds` after the first moment, `start`.
fn clock(start: u64, seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return String::new();
    }
    let at = start.saturating_add((seconds * 1000.0) as u64);
    chrono::DateTime::from_timestamp_millis(i64::try_from(at).unwrap_or(i64::MAX)).map_or_else(
        String::new,
        |t| {
            t.with_timezone(&chrono::Local)
                .format("%m-%d %H:%M")
                .to_string()
        },
    )
}

fn clean_pct(v: f32) -> f32 {
    if v.is_finite() && v >= 0.0 { v } else { 0.0 }
}

fn clean_rate(v: f64) -> f64 {
    if v.is_finite() && v >= 0.0 { v } else { 0.0 }
}

#[cfg(all(test, feature = "visual-tests"))]
impl View {
    /// As fetched over the service connection `session`.
    pub fn with_replay(session: u64, replay: Replay) -> Self {
        Self {
            connection: (session, true),
            selected: replay.frames.len().saturating_sub(1),
            frames: Some(Ok(replay)),
            hours: 1,
            ..Default::default()
        }
    }
}

#[cfg(test)]
impl View {
    pub fn fixture() -> Self {
        let frames = (0..60)
            .map(|i| wtm_core::incidents::Frame {
                at: 1_700_000_000_000 + i * 5000,
                cpu: (45.0 + 30.0 * (i as f32 / 9.0).sin()),
                memory: 12 << 30,
                memory_total: 32 << 30,
                gpu: 12.0,
                network: 1000.0,
                io: 12000.0,
                processes: vec![wtm_core::incidents::Process {
                    target: ProcessRef {
                        pid: 100,
                        create_time: 1000,
                        name: "compiler.exe".into(),
                    },
                    cpu: 32.5,
                    memory: 2 << 30,
                    gpu: 0.0,
                    io: 12000.0,
                    network: 1000.0,
                }],
                partial: false,
                process_network_available: true,
            })
            .collect();
        Self {
            frames: Some(Ok(Replay {
                frames,
                actions: vec![wtm_core::incidents::RecordedAction {
                    at: 1_700_000_295_000,
                    pid: Some(100),
                    name: Some("compiler.exe".into()),
                    level: "Info".into(),
                    message: "Governor applied efficiency mode; system load recovered afterwards"
                        .into(),
                }],
                actions_truncated: false,
            })),
            hours: 1,
            selected: 59,
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(view: &mut View, ctx: &egui::Context, data: &crate::backend::Data) {
        ctx.run_pass(egui::RawInput::default(), |ctx| {
            ctx.root_ui(|ui| {
                view.show(ui, data);
            });
        })
        .drop_without_applying_deltas();
    }

    fn service(session: u64) -> crate::backend::Data {
        crate::backend::Data {
            mode: crate::backend::Mode::Service {
                admin: true,
                verified: true,
            },
            service_session: session,
            ..Default::default()
        }
    }

    fn hold_initial_fetch(
        view: &mut View,
        ctx: &egui::Context,
        data: &crate::backend::Data,
    ) -> std::sync::mpsc::SyncSender<Result<Replay, String>> {
        frame(view, ctx, data);
        assert!(
            view.task.poll().is_some(),
            "replace the synthetic worker result"
        );
        view.task.hold_reply()
    }

    #[test]
    fn a_late_replay_cannot_replace_the_new_connections_history() {
        let ctx = egui::Context::default();
        let mut view = View::default();
        let gate = hold_initial_fetch(&mut view, &ctx, &service(1));
        let replacement = service(2);
        gate.send(View::fixture().frames.unwrap()).unwrap();

        frame(&mut view, &ctx, &replacement);
        assert!(
            view.frames.is_none(),
            "the old frames belong to the first connection"
        );
        assert!(view.task.busy(), "request history from the replacement");
        frame(&mut view, &ctx, &replacement);
        assert!(matches!(&view.frames, Some(Err(e)) if e == "Synthetic view: use a fixture"));
    }

    #[test]
    fn a_reply_for_another_range_is_not_shown_under_this_one() {
        let data = crate::backend::Data::default();
        let ctx = egui::Context::default();
        let mut view = View::default();
        let frame = |view: &mut View| {
            // One pass per frame, so a reply can wait between them.
            ctx.run_pass(egui::RawInput::default(), |ctx| {
                ctx.root_ui(|ui| {
                    view.show(ui, &data);
                });
            })
            .drop_without_applying_deltas();
        };
        // The 24 h fetch starts; its reply waits to be read.
        frame(&mut view);
        assert!(view.task.busy());
        // "7 days" is chosen before that reply is read.
        view.hours = 168;
        view.frames = None;
        frame(&mut view);
        assert!(view.frames.is_none(), "the 24 h reply was taken for 7 days");
        // The 7-day fetch started instead, and its reply is kept.
        assert!(view.task.busy());
        frame(&mut view);
        assert!(view.frames.is_some());
    }

    #[test]
    fn a_crash_in_the_range_selects_its_moment_and_is_listed_there() {
        use crate::crashes::{Crash, Kind};
        use egui_kittest::kittest::Queryable;
        let mut data = crate::backend::Data::default();
        let crash = |unix_ms, name: &str| Crash {
            unix_ms,
            name: name.into(),
            pid: None,
            kind: Kind::Hang,
        };
        // Moment 20 of the fixture, and one from before its range.
        data.crashes.items = vec![
            crash(1_600_000_000_000, "older.exe"),
            crash(1_700_000_101_000, "editor.exe"),
        ];
        let mut h = egui_kittest::Harness::builder()
            .allow_missing_glyphs()
            .with_size([900.0, 900.0])
            .build_ui_state(
                |ui, view: &mut View| {
                    let _ = view.show(ui, &data);
                },
                View::fixture(),
            );
        h.run();
        assert!(
            h.query_by_label("Crashes and hangs near this moment")
                .is_none()
        );
        h.get_by_label("Crashes and hangs in this range (1)")
            .click();
        h.run();
        h.get_by_label_contains("editor.exe").click();
        h.run();
        assert_eq!(h.state().selected, 20);
        assert!(
            h.query_by_label("Crashes and hangs near this moment")
                .is_some()
        );
        assert!(h.query_by_label_contains("older.exe").is_none());
    }

    #[test]
    fn the_time_axis_shows_the_clock_not_seconds_since_the_start() {
        let start = 1_700_000_000_000;
        let local = |ms| {
            chrono::DateTime::from_timestamp_millis(ms)
                .unwrap()
                .with_timezone(&chrono::Local)
                .format("%m-%d %H:%M")
                .to_string()
        };
        assert_eq!(clock(start, 0.0), local(1_700_000_000_000));
        assert_eq!(clock(start, 3600.0), local(1_700_003_600_000));
        // Marks outside the recorded range or time itself have no label.
        assert_eq!(clock(start, -5.0), "");
        assert_eq!(clock(start, f64::NAN), "");
        assert_eq!(clock(u64::MAX, 1.0), "");
    }

    #[test]
    fn sanitizes_non_finite_and_negative_percentages() {
        use egui_kittest::kittest::Queryable;
        let mut view = View::fixture();
        {
            let Ok(replay) = view.frames.as_mut().unwrap() else {
                unreachable!()
            };
            let last = replay.frames.last_mut().unwrap();
            last.cpu = f32::NAN;
            last.gpu = f32::INFINITY;
            last.io = f64::NAN;
            last.network = -10.0;
            last.processes[0].cpu = -5.0;
        }
        let data = crate::backend::Data::default();
        let mut h = egui_kittest::Harness::builder()
            .allow_missing_glyphs()
            .with_size([900.0, 600.0])
            .build_ui(|ui| {
                let _ = view.show(ui, &data);
            });
        h.run();
        assert!(h.query_by_label_contains("NaN").is_none());
        assert!(h.query_by_label_contains("inf%").is_none());
        assert!(h.query_by_label_contains("-5.0%").is_none());
        assert!(h.query_by_label_contains("CPU 0%").is_some());
        assert!(h.query_by_label_contains("GPU 0%").is_some());
        assert!(h.query_by_label_contains("CPU 0.0%").is_some());
    }
}
