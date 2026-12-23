//! Temperature alerts: a notice when a processor, graphics card or drive
//! stays at or above a limit, and another when it has cooled down.
//!
//! Each device is judged by the one temperature its limit is meant for, so
//! limits a drive reports about itself or a graphics card's hot spot never
//! raise an alert. Only new readings count: a reading that is late, or a
//! device missing from one, restarts the wait instead of raising or ending
//! an alert.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant, SystemTime};

use wtm_core::hardware::{HardwareReport, Sensor, SensorKind};

/// Time between readings while only these alerts need them.
pub const READ_EVERY: Duration = Duration::from_secs(5);
/// Readings further apart than this do not show what happened between them,
/// for example while the PC was asleep.
const GAP: Duration = Duration::from_secs(15);
/// Quiet time per device after an alert ended, so a temperature going up
/// and down around the limit does not keep notifying.
const QUIET: Duration = Duration::from_secs(5 * 60);
/// The least time a device must stay below the limit to count as cooled.
const RECOVERY: Duration = Duration::from_secs(30);
/// Notices kept for the Events page.
const NOTICES_KEPT: usize = 50;
/// Toasts shown at most per reading; the others are only listed.
pub const TOASTS_PER_CHECK: usize = 3;
/// Devices followed at most.
const FOLLOWED: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Off by default: on, the sensors are read in the background.
    pub enabled: bool,
    /// Limits in °C.
    pub cpu: f32,
    pub gpu: f32,
    pub ssd: f32,
    pub hdd: f32,
    /// How long a device must stay at or above its limit.
    pub seconds: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            cpu: 90.0,
            gpu: 85.0,
            ssd: 70.0,
            hdd: 55.0,
            seconds: 60,
        }
    }
}

impl Settings {
    fn limit(&self, part: Part) -> f32 {
        match part {
            Part::Cpu => self.cpu,
            Part::Gpu => self.gpu,
            Part::Ssd => self.ssd,
            Part::Hdd => self.hdd,
        }
    }

    fn limit_mut(&mut self, part: Part) -> &mut f32 {
        match part {
            Part::Cpu => &mut self.cpu,
            Part::Gpu => &mut self.gpu,
            Part::Ssd => &mut self.ssd,
            Part::Hdd => &mut self.hdd,
        }
    }
}

/// What kind of device a temperature belongs to; each has its own limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Cpu,
    Gpu,
    Ssd,
    Hdd,
}

impl Part {
    const ALL: [Part; 4] = [Part::Cpu, Part::Gpu, Part::Ssd, Part::Hdd];

    fn label(self) -> &'static str {
        match self {
            Self::Cpu => "CPU",
            Self::Gpu => "GPU",
            Self::Ssd => "SSD",
            Self::Hdd => "HDD",
        }
    }

    /// From a sensor id: LibreHardwareMonitor's `/nvme/0/temperature/0`, or
    /// the NVIDIA driver's `nvidia/<uuid>/2`.
    fn of(id: &str) -> Option<Self> {
        match id.trim_start_matches('/').split('/').next()? {
            "amdcpu" | "intelcpu" | "genericcpu" => Some(Self::Cpu),
            "nvme" | "ssd" => Some(Self::Ssd),
            "hdd" => Some(Self::Hdd),
            "nvidia" | "gpu-nvidia" | "gpu-amd" | "gpu-intel" | "gpu-intel-integrated" => {
                Some(Self::Gpu)
            }
            _ => None,
        }
    }

    /// Whether `sensor` tells how hot the device is. Others of the same kind
    /// are a margin that shrinks with heat ("Distance to TjMax"), the drive's
    /// own limits ("Critical Temperature"), or spots that run hotter by
    /// design (hot spot, memory junction, a drive's controller).
    fn judged_by(self, sensor: &str) -> bool {
        match self {
            // Tctl alone is a fan control value with an offset on some
            // Ryzen models, which report the real one as Tdie.
            Self::Cpu => !sensor.contains("TjMax") && sensor != "Core (Tctl)",
            Self::Gpu => matches!(sensor, "GPU Core" | "GPU temperature"),
            Self::Ssd | Self::Hdd => matches!(sensor, "Composite Temperature" | "Temperature"),
        }
    }
}

/// How hot one device is.
#[derive(Debug, Clone, PartialEq)]
struct Reading {
    /// Tells devices apart, also two of the same model.
    key: String,
    device: String,
    part: Part,
    celsius: f32,
}

/// The temperature of each device in `report`, its hottest where several
/// count (the cores of a processor).
fn readings(report: &HardwareReport) -> Vec<Reading> {
    let mut found: Vec<Reading> = Vec::new();
    for Sensor {
        id,
        device,
        name,
        kind,
        value,
    } in &report.sensors
    {
        // Drives that report no temperature read as 0.
        let Some(celsius) = value.filter(|v| *v > 0.0 && *v <= 150.0) else {
            continue;
        };
        let Some(part) =
            Part::of(id).filter(|part| *kind == SensorKind::Temperature && part.judged_by(name))
        else {
            continue;
        };
        let place = id
            .rsplit_once("/temperature/")
            .or_else(|| id.rsplit_once('/'))
            .map_or(id.as_str(), |(place, _)| place);
        // With the model: drive numbers move when a drive is unplugged.
        let key = format!("{place} {device}");
        match found.iter_mut().find(|r| r.key == key) {
            Some(r) => r.celsius = r.celsius.max(celsius),
            None => found.push(Reading {
                key,
                device: device.clone(),
                part,
                celsius,
            }),
        }
    }
    found
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    /// At or above the limit for `lasted`.
    Hot {
        celsius: f32,
        limit: f32,
        lasted: Duration,
    },
    /// Back below the limit.
    Cooled { limit: f32 },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    pub at: SystemTime,
    pub device: String,
    pub kind: Kind,
}

fn degrees(celsius: f32) -> String {
    format!("{celsius:.0} °C")
}

impl Notice {
    /// A warning while a device is hot, information otherwise.
    pub fn level(&self) -> wtm_ipc::EventLevel {
        match self.kind {
            Kind::Hot { .. } => wtm_ipc::EventLevel::Warn,
            Kind::Cooled { .. } => wtm_ipc::EventLevel::Info,
        }
    }

    /// The notice in the current language.
    pub fn text(&self) -> String {
        let device = self.device.clone();
        match self.kind {
            Kind::Hot {
                celsius,
                limit,
                lasted,
            } => crate::i18n::format(
                "{0} is running hot: {1}. It has been at or above {2} for {3}.",
                &[
                    device,
                    degrees(celsius),
                    degrees(limit),
                    crate::i18n::duration(lasted),
                ],
            ),
            Kind::Cooled { limit } => crate::i18n::format(
                "{0} has cooled down: it is back below {1}.",
                &[device, degrees(limit)],
            ),
        }
    }
}

/// One device, followed between readings.
#[derive(Debug, Clone)]
struct Track {
    part: Part,
    /// First reading at or above the limit, in this run of them.
    above_since: Option<Instant>,
    /// An alert was sent and has not ended.
    alerted: bool,
    /// First reading back below the limit, while alerted.
    below_since: Option<Instant>,
    quiet_until: Option<Instant>,
}

impl Track {
    fn new(part: Part) -> Self {
        Self {
            part,
            above_since: None,
            alerted: false,
            below_since: None,
            quiet_until: None,
        }
    }

    fn interrupt(&mut self) {
        self.above_since = None;
        self.below_since = None;
    }

    fn follow(&mut self, now: Instant, celsius: f32, limit: f32, wait: Duration) -> Option<Kind> {
        if self.alerted {
            if celsius >= limit {
                self.below_since = None;
                return None;
            }
            let since = *self.below_since.get_or_insert(now);
            if now.saturating_duration_since(since) < wait.max(RECOVERY) {
                return None;
            }
            *self = Self {
                quiet_until: Some(now + QUIET),
                ..Self::new(self.part)
            };
            return Some(Kind::Cooled { limit });
        }
        if celsius < limit {
            self.above_since = None;
            return None;
        }
        let since = *self.above_since.get_or_insert(now);
        let lasted = now.saturating_duration_since(since);
        if lasted < wait || self.quiet_until.is_some_and(|q| now < q) {
            return None;
        }
        self.alerted = true;
        self.interrupt();
        Some(Kind::Hot {
            celsius,
            limit,
            lasted,
        })
    }
}

#[derive(Debug, Default)]
pub struct Watch {
    pub settings: Settings,
    tracks: HashMap<String, Track>,
    /// The reading followed last: when it came, and its own time, by which
    /// the same one is recognized when it is handed over again.
    last: Option<(Instant, u64)>,
    /// Newest last.
    pub notices: VecDeque<Notice>,
}

impl Watch {
    pub fn set_settings(&mut self, settings: Settings) {
        let previous = std::mem::replace(&mut self.settings, settings);
        if !settings.enabled {
            self.tracks.clear();
            self.last = None;
            return;
        }
        for track in self.tracks.values_mut() {
            let (before, after) = (previous.limit(track.part), settings.limit(track.part));
            // Earlier readings may not have been over a higher limit, or
            // under a lower one.
            if after > before {
                track.above_since = None;
            } else if after < before {
                track.below_since = None;
            }
        }
    }

    /// Follows one sensor reading, at `unix_ms` by the clock; returns the
    /// notices it gave, also added to [`Self::notices`].
    pub fn update(&mut self, now: Instant, unix_ms: u64, report: &HardwareReport) -> Vec<Notice> {
        if !self.settings.enabled
            || !report.fresh(unix_ms)
            || self.last.is_some_and(|(_, ms)| ms == report.sampled_at_ms)
        {
            return Vec::new();
        }
        let previous = self.last.replace((now, report.sampled_at_ms));
        if previous.is_some_and(|(at, _)| now.saturating_duration_since(at) > GAP) {
            self.tracks.values_mut().for_each(Track::interrupt);
        }
        let readings = readings(report);
        for (key, track) in &mut self.tracks {
            if !readings.iter().any(|r| r.key == *key) {
                track.interrupt();
            }
        }
        let wait = Duration::from_secs(u64::from(self.settings.seconds));
        let mut notices = Vec::new();
        for r in readings {
            let limit = self.settings.limit(r.part);
            if !self.tracks.contains_key(&r.key) {
                if r.celsius < limit || self.tracks.len() >= FOLLOWED {
                    continue;
                }
                self.tracks.insert(r.key.clone(), Track::new(r.part));
            }
            if let Some(track) = self.tracks.get_mut(&r.key)
                && let Some(kind) = track.follow(now, r.celsius, limit, wait)
            {
                notices.push(Notice {
                    at: SystemTime::now(),
                    device: r.device,
                    kind,
                });
            }
        }
        self.tracks.retain(|_, t| {
            t.alerted || t.above_since.is_some() || t.quiet_until.is_some_and(|q| now < q)
        });
        self.notices.extend(notices.iter().cloned());
        while self.notices.len() > NOTICES_KEPT {
            self.notices.pop_front();
        }
        notices
    }
}

/// The hottest device of each kind, for the settings row. The processor and
/// the graphics card are named even without a reading, since an alert on
/// them would then never come.
fn current(report: &HardwareReport) -> String {
    let readings = readings(report);
    Part::ALL
        .into_iter()
        .filter_map(|part| {
            let hottest = readings
                .iter()
                .filter(|r| r.part == part)
                .map(|r| r.celsius)
                .max_by(f32::total_cmp);
            let value = match hottest {
                Some(celsius) => degrees(celsius),
                None if matches!(part, Part::Cpu | Part::Gpu) => {
                    crate::i18n::tr("Unavailable").to_owned()
                }
                None => return None,
            };
            Some(format!("{}: {value}", part.label()))
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

/// The settings row, below the container alerts'.
pub fn settings(ui: &mut eframe::egui::Ui, s: &mut Settings, report: &HardwareReport) {
    use eframe::egui;
    let title = crate::i18n::tr("Notify when a temperature stays above");
    let mut description = crate::i18n::tr(
            "Sensors are then read every 5 s, also in the background, which can keep a hard drive from going to sleep. The CPU temperature needs the PawnIO driver, and the RustWTM service or administrator rights.",
    ).to_owned();
    if s.enabled && report.fresh(wtm_core::hardware::unix_ms()) {
        description.push_str(&format!(
            "\n{}: {}",
            crate::i18n::tr("Now"),
            current(report)
        ));
    }
    crate::theme::option_named_by_control(
        ui,
        crate::theme::icon::BELL,
        title,
        &description,
        |ui| {
            ui.horizontal_wrapped(|ui| {
                for part in Part::ALL {
                    let label = ui.label(part.label());
                    ui.add_enabled(
                        s.enabled,
                        egui::DragValue::new(s.limit_mut(part))
                            .range(30.0..=110.0)
                            .fixed_decimals(0)
                            .suffix(" °C"),
                    )
                    .labelled_by(label.id);
                }
                ui.label(crate::i18n::tr("for"));
                ui.add_enabled(
                    s.enabled,
                    egui::DragValue::new(&mut s.seconds)
                        .range(10..=3600)
                        .suffix(crate::i18n::tr(" s")),
                );
                ui.add_space(8.0);
                ui.label(crate::i18n::tr(if s.enabled { "On" } else { "Off" }));
                crate::theme::switch(ui, &mut s.enabled, title);
            });
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR_MS: u64 = 3_600_000;

    fn sensor(id: &str, device: &str, name: &str, value: f32) -> Sensor {
        Sensor {
            id: id.into(),
            device: device.into(),
            name: name.into(),
            kind: SensorKind::Temperature,
            value: Some(value),
        }
    }

    fn report(secs: u64, sensors: Vec<Sensor>) -> HardwareReport {
        HardwareReport {
            sampled_at_ms: HOUR_MS + secs * 1000,
            sensors,
            ..HardwareReport::default()
        }
    }

    fn cpu(celsius: f32) -> Sensor {
        sensor(
            "/intelcpu/0/temperature/0",
            "Intel Core",
            "CPU Package",
            celsius,
        )
    }

    fn watch() -> Watch {
        Watch {
            settings: Settings {
                enabled: true,
                seconds: 20,
                ..Settings::default()
            },
            ..Watch::default()
        }
    }

    /// Hands over `sensors` read `secs` after the start.
    fn read(w: &mut Watch, start: Instant, secs: u64, sensors: Vec<Sensor>) -> Vec<Notice> {
        w.update(
            start + Duration::from_secs(secs),
            HOUR_MS + secs * 1000,
            &report(secs, sensors),
        )
    }

    /// The processor at `celsius` in every reading from `from` to `to`.
    fn cpu_at(w: &mut Watch, t: Instant, from: u64, to: u64, celsius: f32) -> Vec<(u64, Kind)> {
        (from..=to)
            .step_by(5)
            .flat_map(|s| {
                read(w, t, s, vec![cpu(celsius)])
                    .into_iter()
                    .map(move |n| (s, n.kind))
            })
            .collect()
    }

    fn hot(lasted: u64) -> Kind {
        Kind::Hot {
            celsius: 95.0,
            limit: 90.0,
            lasted: Duration::from_secs(lasted),
        }
    }

    #[test]
    fn an_alert_needs_the_whole_duration_and_ends_after_cooling() {
        let t = Instant::now();
        let mut w = watch();
        assert_eq!(cpu_at(&mut w, t, 0, 15, 95.0), []);
        assert_eq!(cpu_at(&mut w, t, 20, 60, 95.0), [(20, hot(20))], "once");
        // A short dip ends nothing; at least RECOVERY (30 s) is needed.
        assert_eq!(cpu_at(&mut w, t, 65, 75, 60.0), []);
        assert_eq!(cpu_at(&mut w, t, 80, 80, 95.0), []);
        assert_eq!(
            cpu_at(&mut w, t, 85, 120, 60.0),
            [(115, Kind::Cooled { limit: 90.0 })]
        );
        // Hot again soon after: quiet, then told.
        let quiet = 115 + QUIET.as_secs();
        assert_eq!(cpu_at(&mut w, t, 125, quiet - 5, 95.0), []);
        assert_eq!(
            cpu_at(&mut w, t, quiet, quiet + 20, 95.0),
            [(quiet, hot(quiet - 125))]
        );
        assert_eq!(w.notices.len(), 3);
    }

    #[test]
    fn a_repeated_late_or_missing_reading_does_not_count() {
        let t = Instant::now();
        // The same reading again and again.
        let mut w = watch();
        let old = report(0, vec![cpu(95.0)]);
        for s in 0..=9 {
            assert!(
                w.update(t + Duration::from_secs(s), HOUR_MS + s * 1000, &old)
                    .is_empty()
            );
        }
        assert_eq!(w.last, Some((t, HOUR_MS)));
        // Stale by the time it is handed over.
        assert!(
            w.update(t + Duration::from_secs(20), HOUR_MS + 20_000, &old)
                .is_empty()
        );
        // The PC slept: what happened in between is unknown.
        assert_eq!(cpu_at(&mut w, t, 600, 615, 95.0), []);
        assert_eq!(cpu_at(&mut w, t, 620, 620, 95.0), [(620, hot(20))]);

        // The sensor is missing from one reading, or has no value.
        let mut unknown = cpu(95.0);
        unknown.value = None;
        for gap in [Vec::new(), vec![unknown], vec![cpu(f32::NAN)]] {
            let mut w = watch();
            assert_eq!(cpu_at(&mut w, t, 0, 10, 95.0), []);
            assert!(read(&mut w, t, 15, gap).is_empty());
            assert_eq!(cpu_at(&mut w, t, 20, 40, 95.0), [(40, hot(20))]);
        }
    }

    #[test]
    fn each_kind_of_device_has_its_own_limit() {
        let t = Instant::now();
        let mut w = watch();
        w.settings.seconds = 0;
        let sixty = |id: &str, name: &str, sensor_name: &str| sensor(id, name, sensor_name, 60.0);
        let notices = read(
            &mut w,
            t,
            0,
            vec![
                sixty("/amdcpu/0/temperature/2", "Ryzen", "Core (Tctl/Tdie)"),
                sixty("/gpu-nvidia/0/temperature/0", "GeForce", "GPU Core"),
                sixty("/nvme/0/temperature/0", "Fast", "Composite Temperature"),
                sixty("/ssd/1/temperature/0", "Sata", "Temperature"),
                sixty("/hdd/2/temperature/0", "Spinning", "Temperature"),
                sixty("/hdd/3/temperature/0", "Spinning", "Temperature"),
                sixty("/lpc/nct6798d/temperature/1", "Board", "CPU"),
            ],
        );
        let devices: Vec<_> = notices.iter().map(|n| n.device.as_str()).collect();
        assert_eq!(devices, ["Spinning", "Spinning"], "two of one model");
        w.settings.gpu = 60.0;
        let uuid = sixty("nvidia/GPU-1/2", "RTX", "GPU temperature");
        let notices = read(&mut w, t, 5, vec![uuid]);
        assert_eq!(notices.len(), 1, "the NVIDIA driver's reading counts too");
        assert_eq!(notices[0].level(), wtm_ipc::EventLevel::Warn);
        assert_eq!(
            notices[0].text(),
            "RTX is running hot: 60 °C. It has been at or above 60 °C for 0s."
        );
    }

    #[test]
    fn margins_and_limits_reported_as_temperatures_are_not_heat() {
        let r = report(
            0,
            vec![
                sensor("/intelcpu/0/temperature/0", "Core", "CPU Core #1", 41.0),
                sensor("/intelcpu/0/temperature/1", "Core", "CPU Core #2", 44.0),
                sensor(
                    "/intelcpu/0/temperature/9",
                    "Core",
                    "CPU Core #1 Distance to TjMax",
                    59.0,
                ),
                sensor("/amdcpu/0/temperature/0", "Old Ryzen", "Core (Tctl)", 77.0),
                sensor("/amdcpu/0/temperature/1", "Old Ryzen", "Core (Tdie)", 50.0),
                sensor("/gpu-nvidia/0/temperature/0", "RTX", "GPU Core", 55.0),
                sensor("/gpu-nvidia/0/temperature/2", "RTX", "GPU Hot Spot", 88.0),
                sensor(
                    "/gpu-nvidia/0/temperature/3",
                    "RTX",
                    "GPU Memory Junction",
                    96.0,
                ),
                sensor(
                    "/nvme/0/temperature/0",
                    "NVMe",
                    "Composite Temperature",
                    45.0,
                ),
                sensor("/nvme/0/temperature/2", "NVMe", "Temperature #2", 71.0),
                sensor(
                    "/nvme/0/temperature/10",
                    "NVMe",
                    "Warning Temperature",
                    84.0,
                ),
                sensor(
                    "/nvme/0/temperature/11",
                    "NVMe",
                    "Critical Temperature",
                    94.0,
                ),
                // No temperature reported.
                sensor("/hdd/1/temperature/0", "Disk", "Temperature", 0.0),
            ],
        );
        let found: Vec<_> = readings(&r)
            .into_iter()
            .map(|r| (r.device, r.celsius))
            .collect();
        assert_eq!(
            found,
            [
                ("Core".to_owned(), 44.0),
                ("Old Ryzen".to_owned(), 50.0),
                ("RTX".to_owned(), 55.0),
                ("NVMe".to_owned(), 45.0),
            ]
        );
        assert_eq!(current(&r), "CPU: 50 °C · GPU: 55 °C · SSD: 45 °C");
        assert_eq!(
            current(&HardwareReport::default()),
            "CPU: Unavailable · GPU: Unavailable"
        );
    }

    #[test]
    fn changed_settings_restart_only_what_they_touch() {
        let t = Instant::now();
        let mut w = watch();
        assert_eq!(cpu_at(&mut w, t, 0, 15, 95.0), []);
        w.set_settings(Settings {
            gpu: 60.0,
            ..w.settings
        });
        assert_eq!(cpu_at(&mut w, t, 20, 20, 95.0).len(), 1, "another limit");

        let mut w = watch();
        assert_eq!(cpu_at(&mut w, t, 0, 15, 95.0), []);
        w.set_settings(Settings {
            cpu: 94.0,
            ..w.settings
        });
        assert_eq!(cpu_at(&mut w, t, 20, 35, 95.0), []);
        assert_eq!(cpu_at(&mut w, t, 40, 40, 95.0).len(), 1);

        // Off: nothing is followed, and on again starts over.
        let on = w.settings;
        w.set_settings(Settings {
            enabled: false,
            ..on
        });
        assert!(w.tracks.is_empty());
        assert_eq!(cpu_at(&mut w, t, 45, 100, 95.0), []);
        w.set_settings(on);
        assert_eq!(cpu_at(&mut w, t, 105, 120, 95.0), []);
        assert_eq!(cpu_at(&mut w, t, 125, 125, 95.0).len(), 1);
    }

    #[test]
    fn the_settings_row_switches_on_and_shows_what_is_read() {
        use egui_kittest::{Harness, kittest::Queryable};
        let title = "Notify when a temperature stays above";
        let mut report = report(0, vec![cpu(61.0)]);
        report.sampled_at_ms = wtm_core::hardware::unix_ms();
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1000.0, 300.0])
            .build_ui_state(
                move |ui, s: &mut Settings| settings(ui, s, &report),
                Settings::default(),
            );
        h.run_steps(2);
        assert!(h.query_by_label_contains("61 °C").is_none(), "off");
        h.get_by_role_and_label(eframe::egui::accesskit::Role::CheckBox, title)
            .click();
        h.run_steps(2);
        assert!(h.state().enabled);
        assert!(
            h.query_by_label_contains("Now: CPU: 61 °C · GPU: Unavailable")
                .is_some()
        );
    }
}
