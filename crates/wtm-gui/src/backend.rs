//! Background worker: reads from the service when it runs, samples locally
//! otherwise. The UI thread only reads [`Data`] and sends [`UiCommand`]s.

use std::collections::VecDeque;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eframe::egui;
use wtm_core::control::{self, ControlResult, Limiter, ProcessDetails, ProcessRef};
use wtm_core::startup::StartupEntry;
use wtm_core::{Connection, ServiceEntry, Session, StartType};
use wtm_core::{Sampler, Snapshot};
use wtm_policy::{AppStats, Finding, MinuteRow};

pub type CommandLines = std::collections::HashMap<(u32, i64), String>;
/// Account, elevation and architecture per process instance.
pub type FactsMap = std::collections::HashMap<(u32, i64), wtm_core::control::ProcessFacts>;
/// A process's modules with who signed each.
pub type ModuleList = Vec<(wtm_core::Module, wtm_core::Signature)>;
/// Environment variables as `(name, value)` pairs. Its `Debug` shows only
/// how many there are, so printing [`Data`] never prints a secret.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Variables(pub Vec<(String, String)>);

impl std::fmt::Debug for Variables {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Variables({} hidden)", self.0.len())
    }
}
/// Processes with a window Windows marks as not responding, and its title.
pub type HungMap = std::collections::HashMap<u32, String>;
/// Running services by the PID that hosts them.
pub type HostedServices = std::collections::HashMap<u32, Vec<String>>;
/// GDI and USER objects per process instance.
pub type GuiObjects = std::collections::HashMap<(u32, i64), (u32, u32)>;
/// I/O priority and efficiency mode per process, each `None` when it could
/// not be read; read with the GDI and USER objects.
pub type ProcessStates = std::collections::HashMap<
    (u32, i64),
    (
        Option<wtm_core::control::IoPriority>,
        Option<wtm_core::control::EcoQos>,
    ),
>;

/// Groups running services by their host process, names sorted.
pub fn hosted_services(services: &[ServiceEntry]) -> HostedServices {
    let mut hosted = HostedServices::new();
    for s in services.iter().filter(|s| s.pid != 0) {
        let name = if s.display_name.is_empty() {
            &s.name
        } else {
            &s.display_name
        };
        hosted.entry(s.pid).or_default().push(name.clone());
    }
    for names in hosted.values_mut() {
        names.sort_by(|a, b| crate::sort::text(a, b));
    }
    hosted
}

/// Per-app summaries plus the service's current long-term findings.
pub type AppHistory = (Vec<AppStats>, Vec<Finding>);

const NO_SERVICE: &str = "Usage history is recorded by the RustWTM service";
const NO_CONFIG: &str = "The configuration belongs to the RustWTM service";
pub(crate) const NO_TELEGRAM: &str = "The Telegram bot runs in the RustWTM service";

/// Why `what` (one of the constants above) is unavailable: the service is not
/// running, or it is another version that this window cannot talk to.
fn without_service(data: &Mutex<Data>, what: &str) -> String {
    let data = data.lock().unwrap_or_else(PoisonError::into_inner);
    let error = data.service_error.as_deref();
    service_problem(error).describe(what, error)
}

/// Why the window works without the service, from the last connection error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceProblem {
    NotRunning,
    /// The service is an older version: update it.
    Older,
    /// The service is newer than this window: restart or update the window.
    Newer,
    /// Another process serves the pipe in place of the installed service.
    Impostor,
}

impl ServiceProblem {
    pub(crate) fn describe(self, what: &str, error: Option<&str>) -> String {
        let what = crate::i18n::tr(what);
        let error = error.unwrap_or_default();
        match self {
            Self::Older => {
                let __wtm_i18n_0 = &(env!("CARGO_PKG_VERSION"));
                crate::i18n::format(
                    "{0}, but the installed service is a different version ({1}). Update it with the installer of version {2}.",
                    &[
                        what.to_string(),
                        error.to_string(),
                        __wtm_i18n_0.to_string(),
                    ],
                )
            }
            Self::Newer => crate::i18n::format(
                "{0}, but the installed service is newer than this window ({1}). Restart RustWTM, or update it with the latest installer.",
                &[what.to_string(), error.to_string()],
            ),
            Self::Impostor => crate::i18n::format(
                "{0}, but another program answers in its place, so RustWTM does not use it.",
                &[what.to_string()],
            ),
            Self::NotRunning => {
                crate::i18n::format("{0}, which is not running.", &[what.to_string()])
            }
        }
    }
}

/// Reads the error of `wtm_ipc::Client::connect`; its handshake reports
/// "service speaks protocol {service}, client {ours}".
pub fn service_problem(error: Option<&str>) -> ServiceProblem {
    let Some(error) = error else {
        return ServiceProblem::NotRunning;
    };
    if error.contains("not served by the RustWTM service") {
        return ServiceProblem::Impostor;
    }
    if let Some(rest) = error.strip_prefix("service speaks protocol ")
        && let Some((service, client)) = rest.split_once(", client ")
        && let (Ok(service), Ok(client)) = (service.parse::<u32>(), client.parse::<u32>())
    {
        return if service > client {
            ServiceProblem::Newer
        } else {
            ServiceProblem::Older
        };
    }
    if error.contains("protocol") || error.contains("handshake") {
        return ServiceProblem::Older;
    }
    ServiceProblem::NotRunning
}
use wtm_ipc::{Client, Command, Event, EventLevel, Outcome, Request, Response, Status};

const TICK: Duration = Duration::from_secs(1);
/// The window's own disk trace stops when nothing read it for this long.
const LOCAL_DISK_TRACE_IDLE: Duration = Duration::from_secs(30);
/// How long closing the window waits for the worker to finish, so the trace
/// sessions it runs are stopped rather than left to the next sweep.
const WORKER_EXIT_WAIT: Duration = Duration::from_secs(3);
const RECONNECT: Duration = Duration::from_secs(5);
pub const HISTORY_LEN: usize = 300;
/// Seconds of CPU and memory kept for every running process.
pub const PROCESS_HISTORY_LEN: usize = 120;
/// Seconds of history in each logical processor's small graph.
pub const CORE_HISTORY_LEN: usize = 60;
const EVENTS_KEPT: usize = 2000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Starting,
    /// Connected to the engine; `admin` means it accepts control requests,
    /// `verified` that it is the installed service (not a console instance).
    Service { admin: bool, verified: bool },
    /// No service: sampling and controlling with this process's own rights.
    Local,
}

#[derive(Debug, Default)]
pub struct History {
    /// When each point was measured, in Unix milliseconds: one per entry of
    /// every series below, and of the last entries of `cores`.
    pub times: VecDeque<u64>,
    pub cpu: VecDeque<f32>,
    pub memory: VecDeque<f32>,
    pub gpu: VecDeque<f32>,
    /// Bytes per second.
    pub net_rx: VecDeque<f32>,
    pub net_tx: VecDeque<f32>,
    pub io_read: VecDeque<f32>,
    pub io_write: VecDeque<f32>,
    /// Load of every logical processor, last `CORE_HISTORY_LEN` samples.
    pub cores: Vec<VecDeque<f32>>,
    /// Kernel-mode share of every logical processor, measured by this
    /// window (the service does not send it); same length as `cores`.
    pub core_kernel: Vec<VecDeque<f32>>,
    /// The per-processor times of the previous sample.
    core_times: Vec<wtm_sys::system::CpuTimes>,
    /// Each disk's, network adapter's and GPU's readings, aligned with
    /// `times`.
    pub devices: crate::device_facts::DeviceSeries,
    /// The process that used the most CPU in each sample, aligned with
    /// `times`. None for an idle sample, and for points the service sent
    /// when this window connected: they carry no processes.
    pub top_cpu: VecDeque<Option<TopProcess>>,
}

/// The process that used the most CPU in one sample.
#[derive(Debug, Clone, PartialEq)]
pub struct TopProcess {
    pub name: String,
    /// Share of the whole machine, 0..=100, as the system CPU graph.
    pub cpu: f32,
}

impl History {
    /// The busiest process of the sample at `index` of `times`.
    pub fn top_cpu_at(&self, index: usize) -> Option<&TopProcess> {
        if self.top_cpu.len() != self.times.len() {
            return None;
        }
        self.top_cpu.get(index)?.as_ref()
    }
}

/// The process with the most CPU in `processes`, leaving out the System
/// Idle Process; none when nothing used any.
fn top_cpu(processes: &[wtm_core::ProcessInfo]) -> Option<TopProcess> {
    processes
        .iter()
        .filter(|p| p.pid != 0 && p.cpu_percent > 0.0)
        .max_by(|a, b| a.cpu_percent.total_cmp(&b.cpu_percent))
        .map(|p| TopProcess {
            name: p.name.clone(),
            cpu: p.cpu_percent,
        })
}

/// Percent of each processor's time spent in kernel mode (DPCs and
/// interrupts included) between two samples of the same processors.
pub fn kernel_percent(
    before: &[wtm_sys::system::CpuTimes],
    after: &[wtm_sys::system::CpuTimes],
) -> Option<Vec<f32>> {
    (before.len() == after.len() && !after.is_empty()).then(|| {
        before
            .iter()
            .zip(after)
            .map(|(a, b)| {
                // Kernel time includes idle time.
                let kernel = b.kernel.saturating_sub(a.kernel);
                let idle = b.idle.saturating_sub(a.idle);
                let total = kernel + b.user.saturating_sub(a.user);
                if total == 0 {
                    0.0
                } else {
                    (kernel.saturating_sub(idle) as f64 / total as f64 * 100.0) as f32
                }
            })
            .collect()
    })
}

/// Recent samples of one process, oldest first.
#[derive(Debug, Default)]
pub struct ProcessHistory {
    /// When each sample was measured, in Unix milliseconds.
    pub times: VecDeque<u64>,
    pub cpu: VecDeque<f32>,
    /// Private working set, bytes.
    pub memory: VecDeque<f32>,
    /// Bytes per second read and written (files, devices and network
    /// I/O counted by Windows as process I/O).
    pub disk_read: VecDeque<f32>,
    pub disk_write: VecDeque<f32>,
    /// Network bytes per second; zero while the network trace is off.
    pub net_rx: VecDeque<f32>,
    pub net_tx: VecDeque<f32>,
    /// Busiest GPU engine, percent.
    pub gpu: VecDeque<f32>,
}

impl ProcessHistory {
    /// Every series of the history, for trimming them together.
    fn series_mut(&mut self) -> [&mut VecDeque<f32>; 7] {
        [
            &mut self.cpu,
            &mut self.memory,
            &mut self.disk_read,
            &mut self.disk_write,
            &mut self.net_rx,
            &mut self.net_tx,
            &mut self.gpu,
        ]
    }
}

pub type ProcessHistories = std::collections::HashMap<(u32, i64), ProcessHistory>;

#[derive(Debug, Clone)]
pub struct GuiStartup {
    pub serial: u64,
    pub busy: bool,
    pub settings: wtm_core::gui_startup::Settings,
    pub error: Option<String>,
}

#[derive(Debug, Default)]
pub struct Data {
    pub task_manager: Option<Result<wtm_core::task_manager::State, String>>,
    pub task_manager_busy: bool,
    pub task_manager_error: Option<String>,
    pub gui_startup: Option<GuiStartup>,
    pub docker: Arc<wtm_core::docker::State>,
    /// The process owning the foreground window, as last seen (also without
    /// the service, whose status names its app).
    pub foreground_pid: Option<u32>,
    /// Receipt time in this GUI.
    pub sample_received_at: Option<Instant>,
    /// When the shown sample was measured, on this GUI's clock. A sample
    /// received again from the service's cache keeps its old time.
    pub sample_measured_at: Option<Instant>,
    /// The service session that published the shown sample, or none for local sampling.
    pub(crate) sample_service_session: Option<u64>,
    /// Latest sampling failure; cleared only by a successful snapshot.
    pub sample_error: Option<String>,
    pub frequency: Option<Result<wtm_core::power::FrequencyReport, String>>,
    pub cpu_topology: Option<wtm_core::cpu::Topology>,
    pub hardware: wtm_core::hardware::HardwareReport,
    pub mode: Mode,
    pub snapshot: Option<Arc<Snapshot>>,
    pub status: Option<Status>,
    pub events: VecDeque<Event>,
    pub history: History,
    /// Per process, so a selected process shows its recent past at once.
    pub process_history: ProcessHistories,
    pub details: Option<(ProcessRef, Result<ProcessDetails, String>)>,
    /// Processes whose window does not respond, refreshed every sample.
    pub hung: HungMap,
    /// Display names of the running services each process hosts, from the
    /// last service list (refreshed while Processes or Services is open).
    pub hosted_services: HostedServices,
    /// GDI and USER objects per process, read only while one of those
    /// columns is shown (`gui_objects_wanted_ms`, Unix ms).
    pub gui_objects: GuiObjects,
    pub gui_objects_wanted_ms: AtomicU64,
    /// I/O priority and efficiency mode, read with `gui_objects`: they can
    /// change, so they are read again each time.
    pub process_states: ProcessStates,
    /// Where physical memory goes, measured by this window with each sample.
    pub memory_composition: Option<wtm_sys::memory::Composition>,
    /// What the Performance pages list under each device's graphs.
    pub perf_facts: crate::device_facts::Facts,
    /// When a Wi-Fi adapter's page was last shown (Unix ms): its network
    /// details are read only then, since reading them may ask the user for
    /// location access.
    pub wifi_wanted_ms: AtomicU64,
    /// The disk whose page was last shown (number + 1; 0 for none) and when
    /// (Unix ms): its temperature and wear are read only then, since the
    /// query may wake a sleeping drive.
    pub disk_wanted: AtomicU32,
    pub disk_wanted_ms: AtomicU64,
    /// Counts the updates of the snapshot, status, command lines, image
    /// paths and hung windows, so the window can keep what it derives from
    /// them until the next one instead of redoing it every frame.
    pub revision: u64,
    /// The last wait chain analysis; `None` inside while it runs.
    pub wait_report: Option<(ProcessRef, Option<Result<wtm_core::WaitReport, String>>)>,
    /// The loaded modules of a process with their signatures; `None`
    /// inside while they are read.
    pub modules: Option<(ProcessRef, Option<Result<ModuleList, String>>)>,
    /// The account, groups and privileges of a process's token; `None`
    /// inside while it is read.
    pub security: Option<(
        ProcessRef,
        Option<Result<wtm_core::control::TokenReport, String>>,
    )>,
    /// The environment variables of a process; `None` inside while they
    /// are read. Only shown, never logged or saved: they often hold secrets.
    pub environment: Option<(ProcessRef, Option<Result<Variables, String>>)>,
    /// The handles of a process, sorted and counted; `None` inside while
    /// they are read.
    pub handles: Option<(
        ProcessRef,
        Option<Result<crate::handles_view::HandleList, String>>,
    )>,
    /// The top-level windows of a process; `None` inside while they are
    /// read. Titles are only shown, never logged.
    pub windows: Option<(
        ProcessRef,
        Option<Result<crate::windows_view::WindowList, String>>,
    )>,
    /// The memory map of a process, totalled and sorted; `None` inside
    /// while it is read.
    pub memory_map: Option<(
        ProcessRef,
        Option<Result<crate::memory_map_view::MemoryList, String>>,
    )>,
    /// The last "Find handle or DLL" search, filled in process by process.
    pub find: Option<crate::find_view::FindState>,
    /// The threads of a process, read each tick while the panel is drawn
    /// (`threads_wanted_ms`, Unix ms).
    pub threads: Option<crate::threads_view::ThreadsPanel>,
    pub threads_wanted_ms: AtomicU64,
    /// Programs blocked from the network with Windows Firewall.
    pub firewall: Option<Result<Vec<String>, String>>,
    /// Disk bytes per process and file over a few seconds.
    pub disk_activity: Option<Result<(Vec<wtm_core::FileIo>, f64), String>>,
    /// The last "why won't it end" report; `None` inside while it runs.
    pub end_report: Option<(ProcessRef, Option<Result<wtm_core::EndReport, String>>)>,
    pub services: Option<Result<Vec<ServiceEntry>, String>>,
    pub sessions: Option<Result<Vec<Session>, String>>,
    pub connections: Option<Result<Vec<Connection>, String>>,
    pub startup: Option<Vec<StartupEntry>>,
    /// The publisher of each startup command's program, read once per
    /// command.
    pub startup_publishers: std::collections::HashMap<String, Option<String>>,
    /// CPU and disk per program (lower-case image path) at the last
    /// sign-in, or why they cannot be read.
    pub startup_impact: Option<
        Result<std::collections::HashMap<String, wtm_core::startup_impact::BootUsage>, String>,
    >,
    pub app_history: Option<Result<AppHistory, String>>,
    /// Per-minute rows for the app selected in App history.
    /// The per-minute usage of one app over `hours`, or why it could not be
    /// read: the page tells loading, empty and failed apart.
    pub series: Option<(String, u32, Result<Vec<MinuteRow>, String>)>,
    /// The service's per-minute history of the device a Performance page
    /// shows.
    pub device_history: Option<crate::device_history::Loaded>,
    /// Command lines per process instance, read with this window's own
    /// rights (empty when not readable). The service never sends them.
    pub command_lines: CommandLines,
    /// Image path per process instance (empty when not readable).
    pub image_paths: CommandLines,
    /// Small icon per image path; `None` when the file has none.
    pub icons: std::collections::HashMap<String, Option<Arc<wtm_core::IconImage>>>,
    pub descriptions: std::collections::HashMap<String, Option<String>>,
    /// The company in each image's version resource (Task Manager's
    /// Publisher), read with the description.
    pub publishers: std::collections::HashMap<String, Option<String>>,
    /// Mark 32-bit and unsigned programs, as the window's setting says.
    pub mark_programs: bool,
    /// What each image's digital signature says, while they are marked.
    pub trust: crate::program_marks::Trust,
    /// File version per image path; `None` when the file has none.
    pub versions: std::collections::HashMap<String, Option<String>>,
    /// Facts per process instance, read once with this window's own rights.
    pub facts: FactsMap,
    /// The service's configuration file: (path, text).
    pub config: Option<Result<(String, String), String>>,
    /// Processes to announce with a notification when they exit, and since
    /// when.
    pub exit_watches: Vec<(ProcessRef, Instant)>,
    /// The service's Telegram bot settings (admins only).
    pub telegram: Option<Result<wtm_policy::TelegramConfig, String>>,
    pub message: Option<(EventLevel, String)>,
    /// The GUI runs with administrator rights.
    pub elevated: bool,
    /// Pops the window up when the CPU stays overloaded.
    pub alert_watch: crate::alert::AlertWatch,
    /// Notices when a container stays over a CPU or memory limit.
    pub container_alerts: crate::container_alerts::Watch,
    /// Notices when a device stays too hot.
    pub temperature_alerts: crate::temperature_alerts::Watch,
    /// Each container's last 24 hours, kept by the Docker reader.
    pub container_history: crate::container_history::History,
    /// The service's kill list, from the last configuration loaded.
    pub kill_list: Vec<wtm_policy::KillEntry>,
    /// When many copies of one program count as a swarm (the service's
    /// setting once its configuration is loaded).
    pub swarm: wtm_policy::SwarmConfig,
    pub update: UpdateState,
    /// This copy was installed by the MSI, so an installer can update it.
    pub installable: bool,
    /// Why the last attempt to reach the service failed.
    pub service_error: Option<String>,
    /// Changes on each accepted main connection, even if no frame drew the gap.
    pub service_session: u64,
}

impl Data {
    fn has_service_session(&self, session: u64) -> bool {
        self.service_session == session && matches!(self.mode, Mode::Service { .. })
    }

    fn clear_service_cache(&mut self) {
        self.config = None;
        self.kill_list.clear();
        self.swarm = wtm_policy::SwarmConfig::default();
        self.telegram = None;
        self.app_history = None;
        self.series = None;
        self.device_history = None;
    }

    /// Drops the inspector panels' results that belong to a process other
    /// than `target`.
    pub fn forget_panels_of_others(&mut self, target: &ProcessRef) {
        fn keep<T>(slot: &mut Option<(ProcessRef, T)>, target: &ProcessRef) {
            if slot.as_ref().is_some_and(|(t, _)| t != target) {
                *slot = None;
            }
        }
        keep(&mut self.wait_report, target);
        keep(&mut self.modules, target);
        keep(&mut self.security, target);
        keep(&mut self.environment, target);
        keep(&mut self.handles, target);
        keep(&mut self.windows, target);
        keep(&mut self.memory_map, target);
        keep(&mut self.end_report, target);
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum SampleFreshness {
    Waiting,
    Current(Duration),
    Stale(Option<Duration>),
}

fn sample_freshness_allowance(interval: Duration) -> Duration {
    interval.saturating_mul(3).max(Duration::from_secs(5))
}

impl Data {
    fn sampling_service_session(&self) -> Option<u64> {
        matches!(self.mode, Mode::Service { .. }).then_some(self.service_session)
    }

    pub fn sample_freshness(&self, now: Instant) -> SampleFreshness {
        let age = self
            .sample_measured_at
            .or(self.sample_received_at)
            .map(|at| now.saturating_duration_since(at));
        if self.sample_error.is_some() {
            return SampleFreshness::Stale(age);
        }
        let Some(age) = age else {
            return SampleFreshness::Waiting;
        };
        let interval = self
            .snapshot
            .as_ref()
            .and_then(|s| s.interval)
            .unwrap_or(Duration::from_secs(1));
        if age >= sample_freshness_allowance(interval) {
            SampleFreshness::Stale(Some(age))
        } else {
            SampleFreshness::Current(age)
        }
    }
}

pub enum UiCommand {
    SetFrequency(wtm_core::power::FrequencyRequest),
    RestoreFrequency,
    SetCooling {
        channel: String,
        profile: wtm_policy::CoolingProfile,
    },
    Control {
        target: ProcessRef,
        command: Command,
    },
    Inspect(ProcessRef),
    /// What the threads of a process wait for.
    WaitChain(ProcessRef),
    /// Why a process cannot be ended.
    WhyAlive(ProcessRef),
    /// The modules a process has loaded, with their signatures.
    Modules(ProcessRef),
    /// The account, groups and privileges of a process's token.
    /// With `None`, hides them again.
    Security(Option<ProcessRef>),
    /// The environment variables of a process; with `None`, hides them and
    /// lets go of them.
    Environment(Option<ProcessRef>),
    /// The handles of a process; with `None`, hides them.
    Handles(Option<ProcessRef>),
    Windows(Option<ProcessRef>),
    SwitchToWindow(ProcessRef, isize),
    /// The memory map of a process; with `None`, hides it.
    MemoryMap(Option<ProcessRef>),
    /// Searches every process's handles and DLLs for the text; with `None`,
    /// stops the search.
    Find(Option<String>),
    /// Shows (or with `None` hides) the threads of a process.
    Threads(Option<ProcessRef>),
    /// Blocks (`true`) or unblocks a program's network access.
    Firewall {
        path: String,
        block: bool,
    },
    /// Resets an IPv4 TCP connection.
    CloseConnection {
        local: std::net::SocketAddr,
        remote: std::net::SocketAddr,
    },
    /// Refresh one of the on-demand lists.
    Load(Panel),
    LoadHistory {
        hours: u32,
    },
    SetStartup {
        entry: StartupEntry,
        enabled: bool,
    },
    LoadSeries {
        app: String,
        hours: u32,
    },
    /// A device's per-minute history, by the id it has now (`disk:0`).
    LoadDeviceHistory {
        device: String,
        hours: u32,
    },
    Service {
        name: String,
        op: ServiceOp,
    },
    /// Replace the service's configuration file (admin only). With `base`,
    /// only while the service still has that text: an edit built from an
    /// older text would undo what was saved since.
    SaveConfig {
        toml: String,
        base: Option<String>,
    },
    /// Replace the Telegram bot settings (admin only).
    SaveTelegram {
        config: wtm_policy::TelegramConfig,
        session: u64,
    },
    /// Have the service send a test message to the allowed chats.
    TestTelegram {
        session: u64,
    },
    /// Write a full memory dump of the process to the Temp folder.
    CreateDump(ProcessRef),
    /// Notify when the process exits; again to stop watching.
    WatchExit(ProcessRef),
    /// Close and start again the Explorer that shows the desktop.
    RestartExplorer,
    /// Open the real Windows Task Manager once, past RustWTM's replacement.
    OpenWindowsTaskManager,
    /// Disconnect or sign out a logon session.
    Session {
        id: u32,
        op: SessionOp,
    },
    /// Show a message on a logon session's desktop.
    SendMessage {
        id: u32,
        title: String,
        text: String,
    },
    /// Show the process's executable in Explorer.
    OpenLocation(ProcessRef),
    /// Start a program like the Run dialog, optionally as administrator.
    Run {
        line: String,
        elevated: bool,
    },
    /// Start RustWTM again with administrator rights and close this window.
    RestartElevated,
    /// Show a desktop notification with this already translated text.
    Notify(EventLevel, String),
    ConfigureGuiStartup(wtm_core::gui_startup::Change),
    /// None refreshes status; Some changes the machine-wide replacement.
    TaskManager(Option<bool>),
    /// Dismiss the identified CPU alert and stay quiet for the given duration.
    CloseAlert(Instant, Duration),
    /// Stop the alert's countdown: it stays until closed.
    HoldAlert(Instant),
    /// Ask GitHub for the latest release.
    CheckUpdate,
    /// Download, verify and install this release, then restart.
    InstallUpdate(wtm_core::update::Release),
}

impl UiCommand {
    /// Saves `toml`, made from `base`, unless the service's text has
    /// changed since.
    pub fn save_config(base: &str, toml: String) -> Self {
        Self::SaveConfig {
            toml,
            base: Some(base.to_owned()),
        }
    }
}

/// Where the update check stands.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum UpdateState {
    #[default]
    Unknown,
    Checking,
    UpToDate,
    Available(wtm_core::update::Release),
    /// Downloading and verifying, then the installer takes over.
    Installing(wtm_core::update::Release),
    Failed(String),
}

/// The steps of an update, replaceable in tests.
#[derive(Clone, Copy)]
pub struct Updater {
    pub latest: fn() -> Result<wtm_core::update::Release, String>,
    pub download: fn(
        &wtm_core::update::Release,
        &std::path::Path,
    ) -> Result<wtm_core::update::Download, String>,
    pub install: fn(
        &wtm_core::update::Download,
        &std::path::Path,
        wtm_core::update::Version,
    ) -> Result<(), String>,
}

impl Default for Updater {
    fn default() -> Self {
        Self {
            latest: wtm_core::update::latest,
            download: wtm_core::update::download,
            install: wtm_core::update::install,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Panel {
    Sensors,
    Services,
    Users,
    Network,
    Startup,
    /// Only used for refresh timing; loaded via `LoadHistory`.
    History,
    /// The service's configuration file.
    Config,
    /// The Telegram bot settings.
    Telegram,
    /// Which files are read and written right now (Disks tab).
    DiskActivity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionOp {
    Disconnect,
    SignOff,
    /// Write a message to the session's user; the window asks for its text
    /// and sends [`UiCommand::SendMessage`].
    Message,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceOp {
    Start,
    Stop,
    Restart,
    StartType(StartType),
}

pub struct Backend {
    docker: crate::docker_worker::DockerWorker,
    data: Arc<Mutex<Data>>,
    tx: Sender<UiCommand>,
    /// Show desktop notifications for notable service events.
    pub notifications: Arc<AtomicBool>,
    /// Native handle of the main window (0 until known), so it can be shown
    /// while the UI is hidden in the tray.
    pub window: Arc<AtomicIsize>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Backend {
    /// Hangs up on the worker and waits a little for it to end: its trace
    /// sessions are kernel objects that would outlive the window.
    fn drop(&mut self) {
        let (hang_up, _) = mpsc::channel();
        drop(std::mem::replace(&mut self.tx, hang_up));
        if let Some(worker) = self.worker.take() {
            let deadline = Instant::now() + WORKER_EXIT_WAIT;
            while !worker.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            if worker.is_finished() {
                let _ = worker.join();
            }
        }
    }
}

impl Backend {
    pub fn start(ctx: egui::Context) -> Self {
        let data = Arc::new(Mutex::new(Data {
            task_manager: Some(wtm_core::task_manager::status()),
            elevated: wtm_core::launch::is_elevated(),
            installable: std::env::current_exe()
                .is_ok_and(|exe| wtm_core::update::installed_by_msi(&exe)),
            ..Data::default()
        }));
        let (tx, rx) = mpsc::channel();
        let notifications = Arc::new(AtomicBool::new(true));
        let window = Arc::new(AtomicIsize::new(0));
        let docker = crate::docker_worker::DockerWorker::new(
            &data,
            ctx.clone(),
            container_toast(notifications.clone(), notify),
        );
        let mut worker = Worker {
            local_hardware: None,
            temperatures_at: None,
            startup_impact_at: None,
            firewall_at: None,
            threads: Default::default(),
            data: data.clone(),
            ctx,
            notifications: notifications.clone(),
            window: window.clone(),
            raise: raise_window,
            calm: calm_window,
            last_cpu_observation: None,
            updater: Updater::default(),
            client: None,
            pipe: wtm_ipc::PIPE_NAME.to_owned(),
            next_connect: Instant::now(),
            last_event: 0,
            backlog_pending: true,
            notify,
            open: open_location,
            launch: wtm_core::launch::run,
            restart: wtm_core::launch::restart_elevated,
            restart_explorer: wtm_sys::explorer::restart,
            native_task_manager: wtm_core::task_manager::open_windows_task_manager,
            foreground: wtm_core::foreground_fullscreen,
            sampler: local_sampler(),
            disk_trace: None,
            limiter: Limiter::new(),
            controls: None,
            sampler_paused: false,
            facts: crate::device_facts::Collector::default(),
            program_marks: Default::default(),
        };
        let worker = std::thread::Builder::new()
            .name("backend".into())
            .spawn(move || worker.run(&rx))
            .expect("spawn backend thread");
        Self {
            data,
            tx,
            notifications,
            window,
            docker,
            worker: Some(worker),
        }
    }

    pub fn request_docker(&self, selected: Option<&str>) {
        self.docker.request(selected);
    }

    /// Keeps Docker read in the background for container alerts.
    pub fn watch_containers(&self) {
        self.docker.watch();
    }

    /// The data itself, for a window that repaints on its own.
    pub fn shared_data(&self) -> &Arc<Mutex<Data>> {
        &self.data
    }

    pub fn data(&self) -> MutexGuard<'_, Data> {
        self.data.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn send(&self, command: UiCommand) {
        let _ = self.tx.send(command);
    }

    /// A backend without a worker: shows `data` and hands sent commands to
    /// the returned receiver.
    #[cfg(test)]
    pub fn offline(data: Data) -> (Self, Receiver<UiCommand>) {
        let (tx, rx) = mpsc::channel();
        let backend = Self {
            data: Arc::new(Mutex::new(data)),
            tx,
            notifications: Arc::new(AtomicBool::new(true)),
            window: Arc::new(AtomicIsize::new(0)),
            docker: crate::docker_worker::DockerWorker::offline(),
            worker: None,
        };
        (backend, rx)
    }
}

struct CpuObservation {
    measured_at: Instant,
    interval: Duration,
    service_session: Option<u64>,
    taken_at_ms: u64,
}

struct Worker {
    program_marks: crate::program_marks::Checker,
    local_hardware: Option<wtm_core::hardware::LocalHardware>,
    /// When the sensors were last read for temperature alerts.
    temperatures_at: Option<Instant>,
    /// When startup impact was last read.
    startup_impact_at: Option<Instant>,
    /// When the firewall rules RustWTM made were last read.
    firewall_at: Option<Instant>,
    /// Reads the threads panel's process while it is shown.
    threads: crate::threads_view::ThreadReader,
    data: Arc<Mutex<Data>>,
    ctx: egui::Context,
    notifications: Arc<AtomicBool>,
    window: Arc<AtomicIsize>,
    /// Puts the window in front of everything for an alert.
    raise: fn(isize),
    /// Undoes `raise` once the alert is closed.
    calm: fn(isize),
    last_cpu_observation: Option<CpuObservation>,
    updater: Updater,
    client: Option<Client>,
    /// Pipe of the service to connect to.
    pipe: String,
    next_connect: Instant,
    last_event: u64,
    /// The first successful fetch after connecting, even if it has no events.
    backlog_pending: bool,
    /// Shows a desktop notification for an event.
    notify: fn(&Event),
    /// Shows a file in Explorer.
    open: fn(&str) -> io::Result<()>,
    /// Runs a command line, optionally elevated.
    launch: fn(&str, bool) -> Result<(), String>,
    /// Starts RustWTM elevated.
    restart: fn() -> Result<(), String>,
    /// Restarts the desktop's Explorer.
    restart_explorer: fn() -> Result<wtm_sys::explorer::Restarted, String>,
    /// Opens the real Windows Task Manager.
    native_task_manager: fn() -> Result<(), String>,
    /// The process owning the foreground window, and whether that window
    /// covers its monitor (game mode).
    foreground: fn() -> Option<(u32, bool)>,
    sampler: Sampler,
    /// Per-file disk trace when running elevated without the service, and
    /// when it was last read.
    disk_trace: Option<(wtm_core::DiskTracer, Instant)>,
    /// Job handles for limits applied in local mode.
    limiter: Limiter,
    /// Control requests for the service, sent one after another over one
    /// connection of their own (see [`Worker::control`]).
    controls: Option<Sender<(ProcessRef, Command)>>,
    /// The service measured since `sampler` last did: its next sample must
    /// not average over that time.
    sampler_paused: bool,
    /// Reads the device facts of the Performance pages.
    facts: crate::device_facts::Collector,
}

fn unexpected(r: Response) -> io::Error {
    io::Error::other(match r {
        Response::Error(e) => e,
        other => crate::i18n::format("unexpected response: {0}", &[format!("{:?}", other)]),
    })
}

/// Shown when the service hangs up, which it does every time it restarts
/// (an update, "Restart" in Services).
const RECONNECTING: &str = "The RustWTM service went away (it may be restarting); reconnecting…";

/// The warning for a connection that failed during a tick.
fn lost_connection(e: &io::Error) -> String {
    // ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_NOT_CONNECTED.
    let hung_up = matches!(
        e.kind(),
        io::ErrorKind::BrokenPipe | io::ErrorKind::UnexpectedEof
    ) || matches!(e.raw_os_error(), Some(109 | 232 | 233));
    if hung_up {
        crate::i18n::tr(RECONNECTING).to_owned()
    } else {
        crate::i18n::format("Lost connection to service: {0}", &[format!("{}", e)])
    }
}

/// Adds events fetched from the service. Right after connecting it sends its
/// whole backlog again, which replaces the service events already shown;
/// otherwise only events newer than the newest one shown are added. Local
/// events (id 0) are kept.
fn merge_events(events: &mut VecDeque<Event>, fetched: Vec<Event>, backlog: bool) {
    if backlog {
        events.retain(|e| e.id == 0);
    }
    let newest = events.iter().map(|e| e.id).max().unwrap_or(0);
    events.extend(fetched.into_iter().filter(|e| e.id > newest));
    if backlog {
        events.make_contiguous().sort_by_key(|e| e.unix_ms);
    }
    trim(events, EVENTS_KEPT);
}

/// Control errors are written for the command line ("try an elevated
/// prompt"); the window says what to do in the window instead.
fn gui_error(error: &str, elevated: bool) -> String {
    let denied = error
        .strip_prefix("access denied to process ")
        .and_then(|rest| rest.strip_suffix(" (try an elevated prompt)"));
    match denied {
        Some(pid) if elevated => crate::i18n::format(
            "access denied to process {0} (Windows protects it even from administrators)",
            &[pid.to_owned()],
        ),
        Some(pid) => crate::i18n::format(
            "access denied to process {0} (restart RustWTM as administrator)",
            &[pid.to_owned()],
        ),
        None => error.to_owned(),
    }
}

impl Worker {
    fn data(&self) -> MutexGuard<'_, Data> {
        self.data.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn run(&mut self, rx: &Receiver<UiCommand>) {
        self.data().cpu_topology = wtm_core::cpu::topology().ok();
        let mut next_tick = Instant::now();
        let mut last_periodic_repaint = Instant::now();
        loop {
            match rx.recv_timeout(next_tick.saturating_duration_since(Instant::now())) {
                Ok(cmd) => {
                    self.handle(cmd);
                    self.ctx.request_repaint();
                    continue;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            next_tick = Instant::now() + TICK;
            self.stop_idle_disk_trace();
            self.tick();
            self.watch_cpu();
            self.read_temperatures(Instant::now());
            self.watch_temperatures(Instant::now(), wtm_core::hardware::unix_ms());
            self.check_exits();
            let seconds =
                crate::experience::cadence(&self.ctx, self.window.load(Ordering::Relaxed));
            let seconds = crate::numeric_tray::background_interval(&self.ctx)
                .map_or(seconds, |numbers| numbers.min(seconds));
            if last_periodic_repaint.elapsed() >= Duration::from_secs(seconds) {
                self.ctx.request_repaint();
                last_periodic_repaint = Instant::now();
            }
        }
    }

    fn tick(&mut self) {
        self.collect_facts();
        if self.client.is_none() && Instant::now() >= self.next_connect {
            match Client::connect_to(&self.pipe) {
                Ok(c) => {
                    self.client = Some(c);
                    self.last_event = 0;
                    self.backlog_pending = true;
                    let mut data = self.data();
                    data.service_error = None;
                    data.service_session = data.service_session.wrapping_add(1);
                    data.clear_service_cache();
                    // Back again: "reconnecting…" no longer applies.
                    if data.message.as_ref().map(|(_, m)| m.as_str())
                        == Some(crate::i18n::tr(RECONNECTING))
                    {
                        data.message = None;
                    }
                }
                Err(e) => {
                    self.next_connect = Instant::now() + RECONNECT;
                    self.data().service_error = Some(e.to_string());
                }
            }
        }

        let foreground = (self.foreground)();
        self.data().foreground_pid = foreground.map(|(pid, _)| pid);
        if let Some(client) = self.client.as_mut() {
            let admin = client.is_admin();
            let verified = client.is_verified();
            // Lets the governor spare the app the user is working in; a
            // refusal (e.g. an exited process) is harmless.
            if let Some((pid, fullscreen)) = foreground {
                let _ = client.call(&Request::Foreground { pid, fullscreen });
            }
            // Right after connecting: the service's last minutes, so the
            // graphs start full, and its event backlog.
            let fresh = self.backlog_pending;
            let backfill = fresh
                .then(|| match client.call(&Request::Recent) {
                    Ok(Response::Recent(points)) => Some(points),
                    _ => None,
                })
                .flatten();
            match fetch(client, self.last_event) {
                Ok((snapshot, status, events)) => {
                    self.backlog_pending = false;
                    // Skip the backlog fetched right after connecting.
                    if !fresh && self.notifications.load(Ordering::Relaxed) {
                        events.iter().filter(|e| e.notify).for_each(self.notify);
                    }
                    if let Some(last) = events.last() {
                        self.last_event = last.id;
                    }
                    let lookups = snapshot
                        .as_ref()
                        .map(|s| Lookups::fetch(&self.data, &s.processes))
                        .unwrap_or_default();
                    let hung = hung_map();
                    let mut data = self.data();
                    lookups.apply(&mut data);
                    data.hung = hung;
                    data.revision = data.revision.wrapping_add(1);
                    let reload_config = fresh && data.mode == Mode::Local;
                    if let Some(points) = backfill
                        && data.history.cpu.len() < points.len()
                    {
                        fill_history(&mut data.history, &points);
                    }
                    data.mode = Mode::Service { admin, verified };
                    data.status = Some(status);
                    merge_events(&mut data.events, events, fresh);
                    if let Some(s) = snapshot {
                        publish(&mut data, s);
                    } else {
                        data.sample_error = Some("The service has not supplied a sample.".into());
                    }
                    drop(data);
                    if reload_config {
                        self.load(Panel::Config);
                    }
                    refresh_icons(&self.data);
                    self.program_marks.refresh(&self.data);
                    refresh_gui_objects(&self.data);
                    self.threads.refresh(&self.data);
                    self.sampler_paused = true;
                    return;
                }
                Err(e) => {
                    self.client = None;
                    self.next_connect = Instant::now() + RECONNECT;
                    let mut data = self.data();
                    data.mode = Mode::Local;
                    data.status = None;
                    data.clear_service_cache();
                    data.message = Some((EventLevel::Warn, lost_connection(&e)));
                }
            }
        }

        if std::mem::take(&mut self.sampler_paused) {
            self.sampler.restart();
        }
        let sample = self.sampler.sample();
        let lookups = sample
            .as_ref()
            .map(|s| Lookups::fetch(&self.data, &s.processes))
            .unwrap_or_default();
        let hung = hung_map();
        let mut data = self.data();
        lookups.apply(&mut data);
        data.hung = hung;
        data.revision = data.revision.wrapping_add(1);
        publish_local(&mut data, sample);
        drop(data);
        refresh_icons(&self.data);
        self.program_marks.refresh(&self.data);
        refresh_gui_objects(&self.data);
        self.threads.refresh(&self.data);
    }

    /// Refreshes the device facts for the devices of the latest sample.
    fn collect_facts(&mut self) {
        use crate::device_facts::Wanted;
        type Disks = Vec<(u32, Vec<String>)>;
        let (disks, gpus, wanted): (Disks, Vec<String>, Wanted) = {
            let data = self.data();
            let now = wtm_core::hardware::unix_ms();
            let recent = |at: &AtomicU64| now.saturating_sub(at.load(Ordering::Relaxed)) < 10_000;
            let wanted = Wanted {
                wifi: recent(&data.wifi_wanted_ms),
                disk: recent(&data.disk_wanted_ms)
                    .then(|| data.disk_wanted.load(Ordering::Relaxed).checked_sub(1))
                    .flatten(),
            };
            data.snapshot
                .as_ref()
                .map(|s| {
                    (
                        s.system
                            .disks
                            .iter()
                            .filter_map(|d| {
                                Some((d.number()?, d.letters().map(str::to_owned).collect()))
                            })
                            .collect(),
                        s.system.gpus.iter().map(|g| g.luid.clone()).collect(),
                        wanted,
                    )
                })
                .unwrap_or_default()
        };
        let facts = self.facts.collect(&disks, &gpus, wanted);
        let mut data = self.data();
        // Measured with the samples, not by the collector.
        let breakdown = data.perf_facts.breakdown;
        data.perf_facts = facts;
        data.perf_facts.breakdown = breakdown;
    }

    /// Notifies about watched processes that are gone from the snapshot.
    fn check_exits(&mut self) {
        let gone: Vec<(ProcessRef, Instant)> = {
            let mut data = self.data();
            let Some(snap) = data.snapshot.clone() else {
                return;
            };
            let live: std::collections::HashSet<(u32, i64)> = snap
                .processes
                .iter()
                .map(|p| (p.pid, p.create_time))
                .collect();
            let (gone, kept) = std::mem::take(&mut data.exit_watches)
                .into_iter()
                .partition(|(t, _)| !live.contains(&(t.pid, t.create_time)));
            data.exit_watches = kept;
            gone
        };
        for (t, since) in gone {
            (self.notify)(&Event {
                id: 0,
                unix_ms: 0,
                level: EventLevel::Info,
                pid: Some(t.pid),
                name: Some(t.name.clone()),
                message: {
                    let __wtm_i18n_0 = &(t.name);
                    let __wtm_i18n_1 = &(crate::i18n::duration(since.elapsed()));
                    crate::i18n::format(
                        "{0} has exited (watched for {1}).",
                        &[__wtm_i18n_0.to_string(), __wtm_i18n_1.to_string()],
                    )
                },
                notify: true,
            });
        }
    }

    /// Keeps the sensors read while temperature alerts are on, also when no
    /// page shows them.
    fn read_temperatures(&mut self, now: Instant) {
        if !self.data().temperature_alerts.settings.enabled {
            self.temperatures_at = None;
            return;
        }
        let every = crate::temperature_alerts::READ_EVERY;
        if self
            .temperatures_at
            .is_none_or(|at| now.saturating_duration_since(at) >= every)
        {
            self.temperatures_at = Some(now);
            self.load_hardware();
        }
    }

    /// Notifies about devices that stay too hot, from the latest reading.
    fn watch_temperatures(&mut self, now: Instant, unix_ms: u64) {
        let notices = {
            let mut data = self.data();
            let data = &mut *data;
            data.temperature_alerts.update(now, unix_ms, &data.hardware)
        };
        if !self.notifications.load(Ordering::Relaxed) {
            return;
        }
        for notice in notices
            .iter()
            .take(crate::temperature_alerts::TOASTS_PER_CHECK)
        {
            (self.notify)(&Event {
                id: 0,
                unix_ms: 0,
                level: notice.level(),
                pid: None,
                name: None,
                message: notice.text(),
                notify: true,
            });
        }
    }

    /// Raises the CPU alert when the load stays too high.
    fn watch_cpu(&mut self) {
        self.watch_cpu_at(Instant::now());
    }

    fn watch_cpu_at(&mut self, now: Instant) {
        let (fired, closed) = {
            let mut data = self.data.lock().unwrap_or_else(PoisonError::into_inner);
            let sample = data.snapshot.as_ref().and_then(|sample| {
                sample
                    .interval
                    .map(|interval| (sample.system.cpu_percent, interval, sample.taken_at_ms))
            });
            let Some((cpu, interval, taken_at_ms)) = sample
                .filter(|_| matches!(data.sample_freshness(now), SampleFreshness::Current(_)))
            else {
                data.alert_watch.interrupt();
                return;
            };
            let measured = data
                .sample_measured_at
                .or(data.sample_received_at)
                .unwrap_or(now);
            let service_session = data.sampling_service_session();
            if let Some(previous) = &self.last_cpu_observation {
                let source_changed = previous.service_session != service_session;
                // Keep the last identity across failures. A replay cannot restart a streak.
                if !source_changed && taken_at_ms != 0 && previous.taken_at_ms == taken_at_ms {
                    return;
                }
                if source_changed
                    || measured.saturating_duration_since(previous.measured_at)
                        >= sample_freshness_allowance(previous.interval)
                {
                    data.alert_watch.interrupt();
                }
            }
            self.last_cpu_observation = Some(CpuObservation {
                measured_at: measured,
                interval,
                service_session,
                taken_at_ms,
            });
            let was_shown = data.alert_watch.active.is_some();
            let fired = data.alert_watch.update(measured, cpu);
            (fired, was_shown && data.alert_watch.active.is_none())
        };
        if fired {
            (self.raise)(self.window.load(Ordering::Relaxed));
        }
        if closed {
            (self.calm)(self.window.load(Ordering::Relaxed));
        }
    }

    /// Runs `job` on its own thread (it may wait for a UAC prompt) and shows
    /// the message it returns.
    fn in_background(&self, job: impl FnOnce() -> Option<(EventLevel, String)> + Send + 'static) {
        let (data, ctx) = (self.data.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            if let Some(message) = job() {
                data.lock().unwrap_or_else(PoisonError::into_inner).message = Some(message);
                ctx.request_repaint();
            }
        });
    }

    /// Runs `job` on its own thread with its own connection to the service,
    /// so a slow request does not hold up the samples of the main one.
    /// Sends a control request to the service. Requests go one after another
    /// over one connection: a burst (the panic button, ending a swarm)
    /// never exceeds the service's client limit and loses requests. Those
    /// that arrive together are reported together, failures first.
    fn control(&mut self, target: ProcessRef, command: Command) {
        let (pipe, data, ctx) = (self.pipe.clone(), self.data.clone(), self.ctx.clone());
        let controls = self.controls.get_or_insert_with(|| {
            let (tx, rx) = mpsc::channel::<(ProcessRef, Command)>();
            std::thread::spawn(move || {
                while let Ok(first) = rx.recv() {
                    // One connection per batch, closed after it: no client
                    // slot of the service is held while nothing is sent.
                    let mut client: Option<Client> = None;
                    // A batch lasts while requests keep coming in.
                    let mut pending = std::collections::VecDeque::from([first]);
                    let mut reports: Vec<(Command, Vec<Outcome>)> = Vec::new();
                    while let Some((target, command)) = pending.pop_front() {
                        // The service may wait up to seconds for the process.
                        let outcomes = run_on_service(&mut client, &pipe, &target, command);
                        let details = showing(
                            &data.lock().unwrap_or_else(PoisonError::into_inner),
                            &target,
                        )
                        .then(|| match client.as_mut() {
                            Some(c) => inspect_with(c, &target),
                            None => Err(crate::i18n::tr("The service is not reachable").into()),
                        });
                        if let Some(details) = details {
                            let mut data = data.lock().unwrap_or_else(PoisonError::into_inner);
                            if showing(&data, &target) {
                                data.details = Some((target, details));
                            }
                        }
                        match reports.last_mut() {
                            Some((c, all)) if *c == command => all.extend(outcomes),
                            _ => reports.push((command, outcomes)),
                        }
                        pending.extend(rx.try_iter());
                    }
                    // The last report sets the message: a failing one goes last.
                    reports.sort_by_key(|(_, o)| o.iter().any(|o| o.result.is_err()));
                    let mut data = data.lock().unwrap_or_else(PoisonError::into_inner);
                    for (command, outcomes) in reports {
                        report(&mut data, command, outcomes, false);
                    }
                    drop(data);
                    ctx.request_repaint();
                }
            });
            tx
        });
        let _ = controls.send((target, command));
    }

    fn aside(&self, job: impl FnOnce(io::Result<Client>, &Mutex<Data>) + Send + 'static) {
        let (pipe, data, ctx) = (self.pipe.clone(), self.data.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            job(Client::connect_to(&pipe), &data);
            ctx.request_repaint();
        });
    }

    fn handle(&mut self, cmd: UiCommand) {
        match cmd {
            UiCommand::SetFrequency(request) => {
                let result = wtm_core::power::set_frequency(&request);
                self.data().message=Some(match result {Ok(())=>(EventLevel::Info,crate::i18n::tr("Shared CPU frequency limit saved; original values are available in Restore").into()),Err(e)=>(EventLevel::Error,e)});
                self.load(Panel::Sensors);
            }
            UiCommand::RestoreFrequency => {
                let result = wtm_core::power::restore_frequency();
                self.data().message = Some(match result {
                    Ok(()) => (
                        EventLevel::Info,
                        crate::i18n::tr("Original CPU frequency settings restored").into(),
                    ),
                    Err(e) => (EventLevel::Error, e),
                });
                self.load(Panel::Sensors);
            }
            UiCommand::SetCooling { channel, profile } => {
                let result = match self.client.as_mut() {
                    Some(client) if client.is_admin() => {
                        match client.call(&Request::SetCooling { channel, profile }) {
                            Ok(Response::Done) => Ok(()),
                            Ok(other) => Err(unexpected(other).to_string()),
                            Err(e) => Err(e.to_string()),
                        }
                    }
                    _ => Err(crate::i18n::tr(
                        "Cooling needs the matching RustWTM service and an elevated window",
                    )
                    .into()),
                };
                self.data().message = Some(match result {
                    Ok(()) => (
                        EventLevel::Info,
                        crate::i18n::tr("Cooling request applied").into(),
                    ),
                    Err(e) => (EventLevel::Error, e),
                });
                self.load(Panel::Sensors);
            }
            UiCommand::Load(panel) => self.load(panel),
            UiCommand::SetStartup { entry, enabled } => {
                let result = wtm_core::startup::set_startup_enabled(&entry, enabled);
                self.data().message = Some(startup_message(&entry.name, enabled, result));
                self.load(Panel::Startup);
            }
            UiCommand::LoadHistory { hours } => {
                let r = match self.client.as_mut() {
                    None => Err(without_service(&self.data, NO_SERVICE)),
                    Some(c) => match c.call(&Request::History { hours }) {
                        Ok(Response::History { stats, findings }) => Ok((stats, findings)),
                        Ok(other) => Err(unexpected(other).to_string()),
                        Err(e) => Err(e.to_string()),
                    },
                };
                self.data().app_history = Some(r);
            }
            UiCommand::LoadSeries { app, hours } => {
                let rows = match self.client.as_mut() {
                    None => Err(without_service(&self.data, NO_SERVICE)),
                    Some(c) => match c.call(&Request::AppSeries {
                        app: app.clone(),
                        hours,
                    }) {
                        Ok(Response::Series(rows)) => Ok(rows),
                        Ok(Response::Error(e)) => Err(e),
                        Ok(other) => Err(unexpected(other).to_string()),
                        Err(e) => Err(e.to_string()),
                    },
                };
                self.data().series = Some((app, hours, rows));
            }
            UiCommand::LoadDeviceHistory { device, hours } => {
                let result = match self.client.as_mut() {
                    None => Err(without_service(&self.data, NO_SERVICE)),
                    Some(c) => match c.call(&Request::DeviceHistory {
                        device: device.clone(),
                        hours,
                    }) {
                        Ok(Response::DeviceHistory(history)) => Ok(history),
                        Ok(Response::Error(e)) => Err(e),
                        Ok(other) => Err(unexpected(other).to_string()),
                        Err(e) => Err(e.to_string()),
                    },
                };
                self.data().device_history = Some(crate::device_history::Loaded {
                    device,
                    hours,
                    result,
                    at: SystemTime::now(),
                });
            }
            UiCommand::Service {
                name,
                op: ServiceOp::Restart,
            } => {
                // Waits for the service to stop: off the worker thread.
                self.in_background(move || {
                    let result = wtm_core::restart_service(&name, Duration::from_secs(30));
                    Some(service_message(ServiceOp::Restart, &name, result))
                });
            }
            UiCommand::Service { name, op } => {
                let result = match op {
                    ServiceOp::Start => wtm_core::start_service(&name),
                    ServiceOp::Stop => wtm_core::stop_service(&name),
                    ServiceOp::Restart => unreachable!("handled above"),
                    ServiceOp::StartType(t) => wtm_core::set_start_type(&name, t),
                };
                self.data().message = Some(service_message(op, &name, result));
                self.load(Panel::Services);
            }
            UiCommand::WatchExit(target) => {
                let mut data = self.data();
                let before = data.exit_watches.len();
                data.exit_watches.retain(|(t, _)| *t != target);
                let text = if data.exit_watches.len() < before {
                    {
                        let __wtm_i18n_0 = &(target.name);
                        crate::i18n::format(
                            "No longer watching {0}",
                            std::slice::from_ref(__wtm_i18n_0),
                        )
                    }
                } else {
                    let text = {
                        let __wtm_i18n_0 = &(target.name);
                        let __wtm_i18n_1 = &(target.pid);
                        crate::i18n::format(
                            "You will be notified when {0} ({1}) exits",
                            &[__wtm_i18n_0.to_string(), format!("{}", __wtm_i18n_1)],
                        )
                    };
                    data.exit_watches.push((target, Instant::now()));
                    text
                };
                data.message = Some((EventLevel::Info, text));
            }
            UiCommand::CreateDump(target) => {
                self.in_background(move || {
                    Some(match control::create_dump(&target, &std::env::temp_dir()) {
                        Ok(path) => (EventLevel::Info, {
                            let __wtm_i18n_0 = &(target.name);
                            let __wtm_i18n_1 = &(path.display());
                            crate::i18n::format(
                                "Memory dump of {0} written to {1}",
                                &[__wtm_i18n_0.to_string(), format!("{}", __wtm_i18n_1)],
                            )
                        }),
                        Err(e) => (EventLevel::Error, {
                            let __wtm_i18n_0 = &(target.name);
                            crate::i18n::format(
                                "Cannot dump {0}: {1}",
                                &[__wtm_i18n_0.to_string(), format!("{}", e)],
                            )
                        }),
                    })
                });
            }
            UiCommand::SendMessage { id, title, text } => {
                self.data().message =
                    Some(match wtm_sys::sessions::send_message(id, &title, &text) {
                        Ok(()) => (
                            EventLevel::Info,
                            crate::i18n::format("Message sent to session {0}", &[id.to_string()]),
                        ),
                        Err(e) if e.is_access_denied() => (
                            EventLevel::Warn,
                            crate::i18n::format(
                                "Session {0}: access denied (run RustWTM as administrator)",
                                &[id.to_string()],
                            ),
                        ),
                        Err(e) => (
                            EventLevel::Warn,
                            crate::i18n::format(
                                "Session {0}: {1}",
                                &[id.to_string(), e.to_string()],
                            ),
                        ),
                    });
            }
            UiCommand::Session { id, op } => {
                let (result, what) = match op {
                    SessionOp::Disconnect => (
                        wtm_core::disconnect_session(id),
                        crate::i18n::tr("Disconnected"),
                    ),
                    SessionOp::SignOff => {
                        (wtm_core::log_off_session(id), crate::i18n::tr("Signed out"))
                    }
                    // The text is written in the window first.
                    SessionOp::Message => return,
                };
                self.data().message = Some(match result {
                    Ok(()) => (EventLevel::Info, {
                        crate::i18n::format(
                            "{0} session {1}",
                            &[what.to_string(), format!("{}", id)],
                        )
                    }),
                    Err(e) if e.is_access_denied() => (EventLevel::Warn, {
                        crate::i18n::format(
                            "Session {0}: access denied (run RustWTM as administrator)",
                            &[format!("{}", id)],
                        )
                    }),
                    Err(e) => (EventLevel::Warn, {
                        crate::i18n::format(
                            "Session {0}: {1}",
                            &[format!("{}", id), format!("{}", e)],
                        )
                    }),
                });
                self.load(Panel::Users);
            }
            UiCommand::OpenLocation(target) => {
                let opened = control::image_path(&target)
                    .map_err(|e| e.to_string())
                    .and_then(|path| (self.open)(&path).map_err(|e| e.to_string()));
                if let Err(e) = opened {
                    self.data().message = Some((EventLevel::Error, {
                        let __wtm_i18n_0 = &(target.name);
                        crate::i18n::format(
                            "Cannot open the location of {0}: {1}",
                            &[__wtm_i18n_0.to_string(), e.to_string()],
                        )
                    }));
                }
            }
            UiCommand::Run { line, elevated } => {
                let launch = self.launch;
                self.in_background(move || match launch(&line, elevated) {
                    Ok(()) => Some((EventLevel::Info, {
                        crate::i18n::format("Started {0}", std::slice::from_ref(&line))
                    })),
                    Err(e) => Some((EventLevel::Error, {
                        crate::i18n::format(
                            "Cannot run {0}: {1}",
                            &[line.to_string(), e.to_string()],
                        )
                    })),
                });
            }
            UiCommand::RestartExplorer => {
                let restart = self.restart_explorer;
                self.in_background(move || {
                    use wtm_sys::explorer::Restarted;
                    Some(match restart() {
                        Ok(Restarted::Closed) => (
                            EventLevel::Info,
                            crate::i18n::tr("Windows Explorer restarted").to_owned(),
                        ),
                        Ok(Restarted::Ended) => (
                            EventLevel::Info,
                            crate::i18n::tr("Windows Explorer did not close when asked; it was ended and started again").to_owned(),
                        ),
                        Ok(Restarted::RestoredByWindows) => (
                            EventLevel::Info,
                            crate::i18n::tr("Windows brought the desktop back by itself").to_owned(),
                        ),
                        Err(e) => (
                            EventLevel::Error,
                            crate::i18n::format(
                                "Cannot restart Windows Explorer: {0}",
                                std::slice::from_ref(&e),
                            ),
                        ),
                    })
                });
            }
            UiCommand::OpenWindowsTaskManager => {
                let open = self.native_task_manager;
                self.in_background(move || {
                    open().err().map(|e| {
                        (
                            EventLevel::Error,
                            crate::i18n::format(
                                "Cannot open Windows Task Manager: {0}",
                                std::slice::from_ref(&e),
                            ),
                        )
                    })
                });
            }
            UiCommand::Notify(level, message) => (self.notify)(&Event {
                id: 0,
                unix_ms: 0,
                level,
                pid: None,
                name: None,
                message,
                notify: true,
            }),
            UiCommand::RestartElevated => {
                let (restart, ctx) = (self.restart, self.ctx.clone());
                self.in_background(move || match restart() {
                    Ok(()) => {
                        crate::tray::request_exit(&ctx);
                        None
                    }
                    Err(e) => Some((EventLevel::Error, {
                        crate::i18n::format(
                            "Cannot restart as administrator: {0}",
                            std::slice::from_ref(&e),
                        )
                    })),
                });
            }
            UiCommand::TaskManager(enabled) => {
                {
                    let mut data = self.data();
                    if data.task_manager_busy {
                        return;
                    }
                    data.task_manager_busy = true;
                    data.task_manager_error = None;
                }
                let (data, ctx) = (self.data.clone(), self.ctx.clone());
                let worker_data = data.clone();
                let result = std::thread::Builder::new()
                    .name("task-manager-settings".into())
                    .spawn(move || {
                        let result = match enabled {
                            Some(value) => wtm_core::task_manager::configure(value),
                            None => wtm_core::task_manager::status(),
                        };
                        let error = result.err();
                        let status = wtm_core::task_manager::status();
                        let mut data = worker_data.lock().unwrap_or_else(PoisonError::into_inner);
                        data.task_manager = Some(status);
                        data.task_manager_error = error;
                        data.task_manager_busy = false;
                        drop(data);
                        ctx.request_repaint();
                    });
                if let Err(error) = result {
                    let mut data = data.lock().unwrap_or_else(PoisonError::into_inner);
                    data.task_manager_busy = false;
                    data.task_manager_error = Some(error.to_string());
                }
            }
            UiCommand::ConfigureGuiStartup(change) => {
                let serial = {
                    let mut data = self.data();
                    if data.gui_startup.as_ref().is_some_and(|s| s.busy) {
                        return;
                    }
                    let serial = data
                        .gui_startup
                        .as_ref()
                        .map_or(1, |s| s.serial.wrapping_add(1));
                    data.gui_startup = Some(GuiStartup {
                        serial,
                        busy: true,
                        settings: wtm_core::gui_startup::settings(),
                        error: None,
                    });
                    serial
                };
                let (data, ctx) = (self.data.clone(), self.ctx.clone());
                let (thread_data, thread_ctx) = (data.clone(), ctx.clone());
                let result = std::thread::Builder::new()
                    .name("gui-startup".into())
                    .spawn(move || {
                        let error = wtm_core::gui_startup::configure(change).err();
                        let settings = wtm_core::gui_startup::settings();
                        thread_data
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .gui_startup = Some(GuiStartup {
                            serial,
                            busy: false,
                            settings,
                            error,
                        });
                        thread_ctx.request_repaint();
                    });
                if let Err(error) = result {
                    let mut data = data.lock().unwrap_or_else(PoisonError::into_inner);
                    if let Some(status) = data.gui_startup.as_mut() {
                        status.busy = false;
                        status.error = Some(error.to_string());
                    }
                    ctx.request_repaint();
                }
            }
            UiCommand::CheckUpdate => {
                let (data, ctx, latest) =
                    (self.data.clone(), self.ctx.clone(), self.updater.latest);
                if updating(&data) {
                    return;
                }
                // A release already found stays offered if this check fails:
                // being offline for the twice-daily recheck must not hide it.
                let known = match &data.lock().unwrap_or_else(PoisonError::into_inner).update {
                    UpdateState::Available(r) => Some(r.clone()),
                    _ => None,
                };
                set_update(&data, UpdateState::Checking);
                std::thread::spawn(move || {
                    let state = match latest() {
                        Ok(r) if r.is_newer_than(wtm_core::update::current()) => {
                            UpdateState::Available(r)
                        }
                        Ok(_) => UpdateState::UpToDate,
                        Err(e) => known.map_or(UpdateState::Failed(e), UpdateState::Available),
                    };
                    finish_check(&data, state);
                    ctx.request_repaint();
                });
            }
            UiCommand::InstallUpdate(release) => {
                let (data, ctx, updater) = (self.data.clone(), self.ctx.clone(), self.updater);
                if matches!(
                    data.lock().unwrap_or_else(PoisonError::into_inner).update,
                    UpdateState::Installing(_)
                ) {
                    return;
                }
                set_update(&data, UpdateState::Installing(release.clone()));
                std::thread::spawn(move || {
                    let dir = std::env::temp_dir().join("RustWTM-update");
                    let result = (updater.download)(&release, &dir).and_then(|msi| {
                        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
                        (updater.install)(&msi, &exe, release.version)
                    });
                    match result {
                        // The installer replaces our files and starts us again.
                        Ok(()) => crate::tray::request_exit(&ctx),
                        Err(e) => {
                            set_update(&data, UpdateState::Failed(e));
                            ctx.request_repaint();
                        }
                    }
                });
            }
            UiCommand::CloseAlert(started, quiet) => {
                let closed = self
                    .data()
                    .alert_watch
                    .dismiss(started, Instant::now(), quiet);
                if closed {
                    (self.calm)(self.window.load(Ordering::Relaxed));
                }
            }
            UiCommand::HoldAlert(started) => self.data().alert_watch.hold(started),
            UiCommand::SaveConfig { toml, base } => {
                let result = match self.client.as_mut() {
                    None => Err(without_service(&self.data, NO_CONFIG)),
                    Some(c) => {
                        let current = match &base {
                            None => Ok(None),
                            Some(_) => match c.call(&Request::GetConfig) {
                                Ok(Response::Config { toml, .. }) => Ok(Some(toml)),
                                Ok(other) => Err(unexpected(other).to_string()),
                                Err(e) => Err(e.to_string()),
                            },
                        };
                        match current {
                            Err(e) => Err(e),
                            Ok(Some(now)) if base.as_deref() != Some(now.as_str()) => Err(
                                crate::i18n::tr(
                                    "the configuration changed since this page read it; nothing was saved, try again",
                                )
                                .to_owned(),
                            ),
                            Ok(_) => match c.call(&Request::SetConfig { toml }) {
                                Ok(Response::Done) => Ok(()),
                                Ok(other) => Err(unexpected(other).to_string()),
                                Err(e) => Err(e.to_string()),
                            },
                        }
                    }
                };
                self.data().message = Some(match result {
                    Ok(()) => (
                        EventLevel::Info,
                        crate::i18n::tr(
                            "Configuration saved; the service applies it within a second.",
                        )
                        .into(),
                    ),
                    Err(e) => (EventLevel::Error, {
                        crate::i18n::format(
                            "Saving the configuration failed: {0}",
                            std::slice::from_ref(&e),
                        )
                    }),
                });
                self.load(Panel::Config);
            }
            UiCommand::SaveTelegram { config, session } => {
                let current_session = self.data().service_session;
                let result = if session != current_session {
                    Err(crate::i18n::tr(
                        "the configuration changed since this page read it; nothing was saved, try again",
                    )
                    .to_owned())
                } else {
                    match self.client.as_mut() {
                        None => Err(without_service(&self.data, NO_TELEGRAM)),
                        Some(c) => match c.call(&Request::SetTelegram(config)) {
                            Ok(Response::Done) => Ok(()),
                            Ok(other) => Err(unexpected(other).to_string()),
                            Err(e) => Err(e.to_string()),
                        },
                    }
                };
                self.data().message = Some(match result {
                    Ok(()) => (
                        EventLevel::Info,
                        crate::i18n::tr(
                            "Telegram settings saved; the bot follows them within seconds.",
                        )
                        .into(),
                    ),
                    Err(e) => (EventLevel::Error, {
                        crate::i18n::format(
                            "Saving the Telegram settings failed: {0}",
                            std::slice::from_ref(&e),
                        )
                    }),
                });
                self.load(Panel::Telegram);
            }
            UiCommand::TestTelegram { session } => {
                let tested = |result: Result<String, String>| match result {
                    Ok(t) => (EventLevel::Info, t),
                    Err(e) => (EventLevel::Error, {
                        crate::i18n::format("Telegram test failed: {0}", std::slice::from_ref(&e))
                    }),
                };
                if self.client.is_none() {
                    self.data().message =
                        Some(tested(Err(without_service(&self.data, NO_TELEGRAM))));
                    return;
                }
                if !self.data().has_service_session(session) {
                    self.data().message = Some(tested(Err(crate::i18n::tr(
                        "The service connection changed. Run the test again.",
                    )
                    .to_owned())));
                    return;
                }
                // Telegram may take half a minute to answer.
                self.aside(move |client, data| {
                    if !data
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .has_service_session(session)
                    {
                        return;
                    }
                    let result = client.map_err(|e| e.to_string()).and_then(|mut c| {
                        match c.call(&Request::TestTelegram) {
                            Ok(Response::Text(t)) => Ok(t),
                            Ok(other) => Err(unexpected(other).to_string()),
                            Err(e) => Err(e.to_string()),
                        }
                    });
                    let mut data = data.lock().unwrap_or_else(PoisonError::into_inner);
                    if data.has_service_session(session) {
                        data.message = Some(tested(result));
                    }
                });
            }
            UiCommand::WaitChain(target) => {
                self.data().wait_report = Some((target.clone(), None));
                let (data, ctx) = (self.data.clone(), self.ctx.clone());
                std::thread::spawn(move || {
                    let report = wtm_core::wait_chains(target.pid, WAIT_CHAIN_BUDGET)
                        .map_err(|e| e.to_string());
                    let mut d = data.lock().unwrap_or_else(PoisonError::into_inner);
                    // Unless another analysis was asked for meanwhile.
                    if d.wait_report.as_ref().is_some_and(|(t, _)| *t == target) {
                        d.wait_report = Some((target, Some(report)));
                    }
                    drop(d);
                    ctx.request_repaint();
                });
            }
            UiCommand::Firewall { path, block } => {
                let via_service = self.client.as_ref().is_some_and(Client::is_admin);
                let result = if via_service {
                    let client = self.client.as_mut().expect("checked above");
                    match client.call(&Request::Firewall {
                        path: path.clone(),
                        block,
                    }) {
                        Ok(Response::Done) => Ok(()),
                        Ok(other) => Err(unexpected(other).to_string()),
                        Err(e) => Err(e.to_string()),
                    }
                } else if block {
                    wtm_core::firewall::block(&path).map_err(|e| e.to_string())
                } else {
                    wtm_core::firewall::unblock(&path).map_err(|e| e.to_string())
                };
                self.data().message = Some(match (result, block) {
                    (Ok(()), true) => (
                        EventLevel::Info,
                        crate::i18n::format("Network blocked for {0}", std::slice::from_ref(&path)),
                    ),
                    (Ok(()), false) => (
                        EventLevel::Info,
                        crate::i18n::format(
                            "Network unblocked for {0}",
                            std::slice::from_ref(&path),
                        ),
                    ),
                    (Err(e), _) => (
                        EventLevel::Error,
                        crate::i18n::format(
                            "Windows Firewall refused the change for {0}: {1}",
                            &[path.clone(), e],
                        ),
                    ),
                });
                self.data().firewall = Some(firewall_blocked(self.client.as_mut()));
            }
            UiCommand::CloseConnection { local, remote } => {
                let via_service = self.client.as_ref().is_some_and(Client::is_admin);
                let result = if via_service {
                    let client = self.client.as_mut().expect("checked above");
                    match client.call(&Request::CloseConnection { local, remote }) {
                        Ok(Response::Done) => Ok(()),
                        Ok(other) => Err(unexpected(other).to_string()),
                        Err(e) => Err(e.to_string()),
                    }
                } else {
                    wtm_core::close_tcp(local, remote).map_err(|e| e.to_string())
                };
                self.data().message = Some(match result {
                    Ok(()) => (
                        EventLevel::Info,
                        crate::i18n::format(
                            "Connection {0} → {1} closed",
                            &[local.to_string(), remote.to_string()],
                        ),
                    ),
                    Err(e) => (
                        EventLevel::Error,
                        crate::i18n::format(
                            "Cannot close the connection {0} → {1}: {2}",
                            &[local.to_string(), remote.to_string(), e],
                        ),
                    ),
                });
                self.load(Panel::Network);
            }
            UiCommand::Threads(target) => {
                {
                    let mut d = self.data();
                    d.threads = target.map(crate::threads_view::ThreadsPanel::new);
                    d.threads_wanted_ms
                        .store(wtm_core::hardware::unix_ms(), Ordering::Relaxed);
                }
                self.threads.refresh(&self.data);
            }
            UiCommand::Modules(target) => {
                self.data().modules = Some((target.clone(), None));
                let (data, ctx) = (self.data.clone(), self.ctx.clone());
                std::thread::spawn(move || {
                    // Off the critical path: reading files and catalogs.
                    let _ = wtm_core::control::enter_background_mode();
                    let result = wtm_core::process_modules(target.pid, target.create_time)
                        .map(|mods| {
                            mods.into_iter()
                                .map(|m| {
                                    let s = cached_signature(&m.path);
                                    (m, s)
                                })
                                .collect()
                        })
                        .map_err(|e| e.to_string());
                    let mut d = data.lock().unwrap_or_else(PoisonError::into_inner);
                    if d.modules.as_ref().is_some_and(|(t, _)| *t == target) {
                        d.modules = Some((target, Some(result)));
                    }
                    drop(d);
                    ctx.request_repaint();
                });
            }
            UiCommand::Security(None) => self.data().security = None,
            UiCommand::Security(Some(target)) => {
                self.data().security = Some((target.clone(), None));
                let (data, ctx) = (self.data.clone(), self.ctx.clone());
                std::thread::spawn(move || {
                    // Naming a domain group may wait on the network.
                    let result = wtm_core::control::token(&target).map_err(|e| e.to_string());
                    let mut d = data.lock().unwrap_or_else(PoisonError::into_inner);
                    if d.security.as_ref().is_some_and(|(t, _)| *t == target) {
                        d.security = Some((target, Some(result)));
                    }
                    drop(d);
                    ctx.request_repaint();
                });
            }
            UiCommand::Environment(None) => self.data().environment = None,
            UiCommand::Handles(None) => self.data().handles = None,
            UiCommand::Windows(None) => self.data().windows = None,
            UiCommand::Windows(Some(target)) => {
                self.data().windows = Some((target.clone(), None));
                let (data, ctx) = (self.data.clone(), self.ctx.clone());
                std::thread::spawn(move || {
                    let result = wtm_core::control::windows(&target)
                        .map(crate::windows_view::WindowList::from)
                        .map_err(|e| e.to_string());
                    let mut d = data.lock().unwrap_or_else(PoisonError::into_inner);
                    if d.windows.as_ref().is_some_and(|(t, _)| *t == target) {
                        d.windows = Some((target, Some(result)));
                    }
                    drop(d);
                    ctx.request_repaint();
                });
            }
            UiCommand::SwitchToWindow(target, handle) => {
                let (data, ctx) = (self.data.clone(), self.ctx.clone());
                std::thread::spawn(move || {
                    let switched = wtm_core::control::switch_to_window(&target, handle);
                    // Read again: the window may be restored, or gone.
                    let result = switched
                        .and_then(|outcome| {
                            wtm_core::control::windows(&target).map(|w| {
                                let mut list = crate::windows_view::WindowList::from(w);
                                list.switched = Some(outcome);
                                list
                            })
                        })
                        .map_err(|e| e.to_string());
                    let mut d = data.lock().unwrap_or_else(PoisonError::into_inner);
                    if d.windows.as_ref().is_some_and(|(t, _)| *t == target) {
                        d.windows = Some((target, Some(result)));
                    }
                    drop(d);
                    ctx.request_repaint();
                });
            }
            UiCommand::MemoryMap(None) => self.data().memory_map = None,
            UiCommand::Find(None) => {
                if let Some(f) = &self.data().find {
                    f.cancel.store(true, Ordering::Release);
                }
            }
            UiCommand::Find(Some(query)) => {
                let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                let generation = {
                    let mut d = self.data();
                    // A new search stops the one before.
                    if let Some(f) = &d.find {
                        f.cancel.store(true, Ordering::Release);
                    }
                    let generation = d.find.as_ref().map_or(1, |f| f.generation + 1);
                    d.find = Some(crate::find_view::FindState {
                        generation,
                        query: query.clone(),
                        cancel: cancel.clone(),
                        ..Default::default()
                    });
                    generation
                };
                let (data, ctx) = (self.data.clone(), self.ctx.clone());
                std::thread::spawn(move || {
                    // Off the critical path: it opens every process in turn.
                    let _ = wtm_core::control::enter_background_mode();
                    wtm_core::find::find(
                        &query,
                        &cancel,
                        wtm_core::find::FindLimits::default(),
                        |hits, progress| {
                            let mut d = data.lock().unwrap_or_else(PoisonError::into_inner);
                            if let Some(f) = d.find.as_mut().filter(|f| f.generation == generation)
                            {
                                f.hits.extend(hits);
                                f.progress = progress.clone();
                            }
                            drop(d);
                            ctx.request_repaint();
                        },
                    );
                });
            }
            UiCommand::MemoryMap(Some(target)) => {
                self.data().memory_map = Some((target.clone(), None));
                let (data, ctx) = (self.data.clone(), self.ctx.clone());
                std::thread::spawn(move || {
                    // Off the critical path: naming mapped files.
                    let _ = wtm_core::control::enter_background_mode();
                    let result = wtm_core::control::memory_map(&target)
                        .map(crate::memory_map_view::MemoryList::from)
                        .map_err(|e| e.to_string());
                    let mut d = data.lock().unwrap_or_else(PoisonError::into_inner);
                    if d.memory_map.as_ref().is_some_and(|(t, _)| *t == target) {
                        d.memory_map = Some((target, Some(result)));
                    }
                    drop(d);
                    ctx.request_repaint();
                });
            }
            UiCommand::Handles(Some(target)) => {
                self.data().handles = Some((target.clone(), None));
                let (data, ctx) = (self.data.clone(), self.ctx.clone());
                std::thread::spawn(move || {
                    // Off the critical path: naming files and keys.
                    let _ = wtm_core::control::enter_background_mode();
                    // With this window's rights only, never the service's.
                    let result = wtm_core::control::handles(&target)
                        .map(crate::handles_view::HandleList::from)
                        .map_err(|e| e.to_string());
                    let mut d = data.lock().unwrap_or_else(PoisonError::into_inner);
                    if d.handles.as_ref().is_some_and(|(t, _)| *t == target) {
                        d.handles = Some((target, Some(result)));
                    }
                    drop(d);
                    ctx.request_repaint();
                });
            }
            UiCommand::Environment(Some(target)) => {
                self.data().environment = Some((target.clone(), None));
                let (data, ctx) = (self.data.clone(), self.ctx.clone());
                std::thread::spawn(move || {
                    // With this window's rights only, never the service's.
                    let result = wtm_core::control::environment(&target)
                        .map(Variables)
                        .map_err(|e| e.to_string());
                    let mut d = data.lock().unwrap_or_else(PoisonError::into_inner);
                    if d.environment.as_ref().is_some_and(|(t, _)| *t == target) {
                        d.environment = Some((target, Some(result)));
                    }
                    drop(d);
                    ctx.request_repaint();
                });
            }
            UiCommand::WhyAlive(target) => {
                self.data().end_report = Some((target.clone(), None));
                let (data, ctx) = (self.data.clone(), self.ctx.clone());
                std::thread::spawn(move || {
                    let report = wtm_core::why_alive(target.pid, target.create_time)
                        .map_err(|e| e.to_string());
                    let mut d = data.lock().unwrap_or_else(PoisonError::into_inner);
                    if d.end_report.as_ref().is_some_and(|(t, _)| *t == target) {
                        d.end_report = Some((target, Some(report)));
                    }
                    drop(d);
                    ctx.request_repaint();
                });
            }
            UiCommand::Inspect(target) => {
                let result = match self.client.as_mut() {
                    Some(c) => inspect_with(c, &target),
                    None => control::inspect(&target).map_err(|e| e.to_string()),
                };
                let mut data = self.data();
                // Another process chosen: the panels read for the previous
                // one go, so coming back reads them again rather than
                // showing an old read as if it were current.
                data.forget_panels_of_others(&target);
                data.details = Some((target, result));
            }
            UiCommand::Control { target, command } => {
                // A limit this window set while it ran without the service is
                // held by its own job handle: only it can change or lift it.
                let ours = matches!(command, Command::Limit(_) | Command::Unlimit)
                    && self.limiter.is_limited(&target);
                if !ours && self.client.as_ref().is_some_and(Client::is_admin) {
                    self.control(target, command);
                } else {
                    let outcomes = self.run_local(&target, command);
                    report(&mut self.data(), command, outcomes, true);
                    // The side panel, if it shows this process, reflects the change.
                    if showing(&self.data(), &target) {
                        self.handle(UiCommand::Inspect(target));
                    }
                }
            }
        }
    }

    /// Startup impact through the service (which may read Windows' reports)
    /// or, in an elevated window, directly; the reports are this account's.
    fn startup_impact(
        &mut self,
    ) -> Result<Vec<(String, wtm_core::startup_impact::BootUsage)>, String> {
        match self.client.as_mut() {
            Some(c) => match c.call(&Request::StartupImpact) {
                Ok(Response::StartupImpact(list)) => Ok(list),
                Ok(other) => Err(unexpected(other).to_string()),
                Err(e) => Err(e.to_string()),
            },
            None if wtm_core::launch::is_elevated() => wtm_sys::security::current_user_sid()
                .map_err(|e| e.to_string())
                .and_then(|sid| {
                    wtm_core::startup_impact::read_for(
                        &wtm_core::startup_impact::default_dir(),
                        &sid,
                    )
                }),
            None => Err(crate::i18n::tr(
                "Startup impact needs the RustWTM service or administrator rights.",
            )
            .to_owned()),
        }
    }

    /// The latest sensor readings, from the service or, without it, from this
    /// window's own reader.
    fn load_hardware(&mut self) {
        if let Some(client) = self.client.as_mut() {
            match client.call(&Request::Hardware) {
                Ok(Response::Hardware(report)) => {
                    self.data().hardware = report;
                    self.local_hardware = None;
                }
                Ok(other) => self.data().hardware.notice = unexpected(other).to_string(),
                Err(e) => self.data().hardware.notice = e.to_string(),
            }
        } else {
            let report = self
                .local_hardware
                .get_or_insert_with(wtm_core::hardware::LocalHardware::start)
                .snapshot();
            self.data().hardware = report;
        }
    }

    fn load(&mut self, panel: Panel) {
        match panel {
            Panel::Sensors => {
                let frequency = wtm_core::power::frequency_report();
                self.data().frequency = Some(frequency);
                self.load_hardware();
            }
            Panel::Services => {
                let r = wtm_core::list_services().map_err(|e| e.to_string());
                let mut data = self.data();
                if let Ok(services) = &r {
                    data.hosted_services = hosted_services(services);
                }
                data.services = Some(r);
            }
            Panel::Users => {
                let r = wtm_core::sessions().map_err(|e| e.to_string());
                self.data().sessions = Some(r);
            }
            Panel::History => {}
            Panel::Config => {
                let r = match self.client.as_mut() {
                    None => Err(without_service(&self.data, NO_CONFIG)),
                    Some(c) => match c.call(&Request::GetConfig) {
                        Ok(Response::Config { toml, path }) => Ok((path, toml)),
                        Ok(other) => Err(unexpected(other).to_string()),
                        Err(e) => Err(e.to_string()),
                    },
                };
                let mut data = self.data();
                // Kept parsed for the panic button, which every tab offers.
                let parsed = r
                    .as_ref()
                    .ok()
                    .and_then(|(_, text)| wtm_policy::Config::from_toml(text).ok());
                data.kill_list = parsed.as_ref().map(|c| c.kill.clone()).unwrap_or_default();
                data.swarm = parsed.map(|c| c.swarm).unwrap_or_default();
                data.config = Some(r);
            }
            Panel::Telegram => {
                let r = match self.client.as_mut() {
                    None => Err(without_service(&self.data, NO_TELEGRAM)),
                    Some(c) => match c.call(&Request::GetTelegram) {
                        Ok(Response::Telegram(cfg)) => Ok(cfg),
                        Ok(other) => Err(unexpected(other).to_string()),
                        Err(e) => Err(e.to_string()),
                    },
                };
                self.data().telegram = Some(r);
            }
            Panel::Startup => {
                let list = wtm_core::startup::list_startup();
                let known = self.data().startup_publishers.clone();
                // Each command once, and only programs on local fixed drives:
                // this thread also carries out commands, and a mapped share
                // or an empty removable drive could hold it.
                let found: Vec<(String, Option<String>)> = list
                    .iter()
                    .filter(|e| !known.contains_key(&e.command))
                    .take(128)
                    .map(|e| {
                        let publisher =
                            wtm_core::startup::executable(&e.command, |v| std::env::var(v).ok())
                                .filter(|path| wtm_sys::volumes::stays_on_fixed_drives(path))
                                .and_then(|path| wtm_sys::image_metadata::company(&path));
                        (e.command.clone(), publisher)
                    })
                    .collect();
                // Written once per sign-in: read at most once a minute.
                let impact = if self
                    .startup_impact_at
                    .is_none_or(|at| at.elapsed() >= Duration::from_secs(60))
                {
                    self.startup_impact_at = Some(Instant::now());
                    Some(self.startup_impact())
                } else {
                    None
                };
                let mut data = self.data();
                data.startup_publishers.extend(found);
                data.startup = Some(list);
                if let Some(impact) = impact {
                    data.startup_impact = Some(impact.map(|l| l.into_iter().collect()));
                }
            }
            Panel::DiskActivity => {
                let result = match self.client.as_mut() {
                    Some(c) => match c.call(&Request::DiskActivity) {
                        Ok(Response::DiskActivity { files, seconds }) => Ok((files, seconds)),
                        Ok(other) => Err(unexpected(other).to_string()),
                        Err(e) => Err(e.to_string()),
                    },
                    None if wtm_core::launch::is_elevated() => self.local_disk_activity(),
                    None => Err(crate::i18n::tr(
                        "Which files are read and written needs the RustWTM service or administrator rights.",
                    )
                    .to_owned()),
                };
                self.data().disk_activity = Some(result);
            }
            Panel::Network => {
                let r = wtm_core::connections().map_err(|e| e.to_string());
                self.data().connections = Some(r);
                // Rules change rarely: read after each change made here, and
                // once a minute for those made elsewhere or a failed read.
                if self
                    .firewall_at
                    .is_none_or(|t| t.elapsed() >= FIREWALL_REREAD)
                    || self.data().firewall.is_none()
                {
                    self.firewall_at = Some(Instant::now());
                    let blocked = firewall_blocked(self.client.as_mut());
                    self.data().firewall = Some(blocked);
                }
            }
        }
    }

    /// Stops the window's own disk trace when nothing reads it any more, or
    /// once the service, which runs its own, answers instead.
    fn stop_idle_disk_trace(&mut self) {
        if self.disk_trace.as_ref().is_some_and(|(_, taken)| {
            self.client.is_some() || taken.elapsed() >= LOCAL_DISK_TRACE_IDLE
        }) {
            self.disk_trace = None;
        }
    }

    /// Reads the window's own per-file disk trace, starting it if needed.
    fn local_disk_activity(&mut self) -> Result<(Vec<wtm_core::FileIo>, f64), String> {
        if self.disk_trace.is_none() {
            wtm_core::stop_trace_orphans(wtm_core::GUI_DISK_TRACE);
            let name = wtm_core::trace_session_name(wtm_core::GUI_DISK_TRACE);
            let tracer = wtm_core::DiskTracer::start(&name).map_err(|e| e.to_string())?;
            self.disk_trace = Some((tracer, Instant::now()));
        }
        let (tracer, taken) = self.disk_trace.as_mut().expect("started above");
        let seconds = taken.elapsed().as_secs_f64();
        *taken = Instant::now();
        Ok((tracer.take(), seconds))
    }

    fn run_local(&mut self, t: &ProcessRef, command: Command) -> Vec<Outcome> {
        let one = |r: ControlResult<()>| {
            vec![Outcome {
                target: t.clone(),
                result: r.map_err(|e| e.to_string()),
            }]
        };
        match command {
            Command::Kill => one(control::kill(t)),
            Command::KillTree => {
                let snapshot = self.data().snapshot.clone();
                let procs = snapshot.as_deref().map_or(&[][..], |s| &s.processes);
                control::kill_tree(t, procs)
                    .into_iter()
                    .map(|(target, r)| Outcome {
                        target,
                        result: r.map_err(|e| e.to_string()),
                    })
                    .collect()
            }
            Command::Suspend => one(control::suspend(t)),
            Command::Resume => one(control::resume(t)),
            Command::Priority(p) => one(control::set_priority(t, p)),
            Command::Affinity(mask) => one(control::set_affinity(t, mask)),
            Command::AffinityTier(selection) => one(control::set_core_affinity(t, selection)),
            Command::EcoQos(mode) => one(control::set_eco_qos(t, mode)),
            Command::Limit(limits) => one(self.limiter.apply(t, limits)),
            Command::Unlimit => one(self.limiter.lift(t)),
            Command::TrimMemory => one(control::trim_memory(t)),
        }
    }
}

/// Shows what a control command did; `local` ones are also logged as events
/// (the service logs its own).
fn report(data: &mut Data, command: Command, mut outcomes: Vec<Outcome>, local: bool) {
    // Through the service the request already had administrator rights.
    let privileged = data.elevated || !local;
    for o in &mut outcomes {
        if let Err(e) = &mut o.result {
            *e = gui_error(e, privileged);
        }
    }
    let outcomes = &outcomes[..];
    {
        let failures: Vec<&Outcome> = outcomes.iter().filter(|o| o.result.is_err()).collect();
        data.message = Some(match failures.first() {
            None => (
                EventLevel::Info,
                format!("{} — {}", describe(command), names(outcomes)),
            ),
            Some(o) => (EventLevel::Warn, {
                let __wtm_i18n_0 = &(describe(command));
                let __wtm_i18n_1 = &(o.target.name);
                let __wtm_i18n_2 = &(o.target.pid);
                let __wtm_i18n_3 = &(o.result.as_ref().err().map_or("", String::as_str));
                crate::i18n::format(
                    "{0} failed for {1} ({2}): {3}",
                    &[
                        __wtm_i18n_0.to_string(),
                        __wtm_i18n_1.to_string(),
                        format!("{}", __wtm_i18n_2),
                        __wtm_i18n_3.to_string(),
                    ],
                )
            }),
        });
        if local {
            // The service logs its own events; record local actions ourselves.
            let unix_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64);
            for o in outcomes {
                data.events.push_back(Event {
                    id: 0,
                    unix_ms,
                    level: if o.result.is_ok() {
                        EventLevel::Info
                    } else {
                        EventLevel::Warn
                    },
                    pid: Some(o.target.pid),
                    name: Some(o.target.name.clone()),
                    message: match &o.result {
                        Ok(()) => {
                            let __wtm_i18n_0 = &(describe(command));
                            crate::i18n::format("Local: {0}", std::slice::from_ref(__wtm_i18n_0))
                        }
                        Err(e) => {
                            let __wtm_i18n_0 = &(describe(command));
                            crate::i18n::format(
                                "Local: {0} failed: {1}",
                                &[__wtm_i18n_0.to_string(), e.to_string()],
                            )
                        }
                    },
                    notify: false,
                });
            }
            trim(&mut data.events, EVENTS_KEPT);
        }
    }
}

fn startup_message(name: &str, enabled: bool, result: io::Result<()>) -> (EventLevel, String) {
    let verb = if enabled {
        crate::i18n::tr("Enabled")
    } else {
        crate::i18n::tr("Disabled")
    };
    match result {
        Ok(()) => (EventLevel::Info, {
            crate::i18n::format(
                "{0} startup entry {1}",
                &[verb.to_string(), name.to_string()],
            )
        }),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => (EventLevel::Warn, {
            crate::i18n::format(
                "{0}: access denied (all-users entries need administrator)",
                &[name.to_string()],
            )
        }),
        Err(e) => (EventLevel::Warn, format!("{name}: {e}")),
    }
}

fn service_message(
    op: ServiceOp,
    name: &str,
    result: wtm_core::Result<()>,
) -> (EventLevel, String) {
    match result {
        Ok(()) => (EventLevel::Info, format!("{op:?}: {name}")),
        Err(e) if e.is_access_denied() => (EventLevel::Warn, {
            crate::i18n::format(
                "{0} {1}: access denied (run RustWTM as administrator)",
                &[format!("{:?}", op), name.to_string()],
            )
        }),
        Err(e) => (EventLevel::Warn, {
            crate::i18n::format(
                "{0} {1} failed: {2}",
                &[format!("{:?}", op), name.to_string(), format!("{}", e)],
            )
        }),
    }
}

fn inspect_with(client: &mut Client, target: &ProcessRef) -> Result<ProcessDetails, String> {
    match client.call(&Request::Inspect(target.clone())) {
        Ok(Response::Details(d)) => Ok(d),
        Ok(other) => Err(unexpected(other).to_string()),
        Err(e) => Err(e.to_string()),
    }
}

/// Whether the side panel shows `target` (its details are loaded or loading).
fn showing(data: &Data, target: &ProcessRef) -> bool {
    data.details.as_ref().is_some_and(|(r, _)| r == target)
}

/// One control request over `client`, connecting first (again, after a
/// failure) when there is no connection.
fn run_on_service(
    client: &mut Option<Client>,
    pipe: &str,
    target: &ProcessRef,
    command: Command,
) -> Vec<Outcome> {
    if client.is_none() {
        match Client::connect_to(pipe) {
            Ok(c) => *client = Some(c),
            Err(e) => return vec![failed(target, e.to_string())],
        }
    }
    let Some(c) = client.as_mut() else {
        return Vec::new();
    };
    let request = Request::Control {
        target: target.clone(),
        command,
    };
    match c.call(&request) {
        Ok(Response::Control(o)) => o,
        Ok(other) => vec![failed(target, unexpected(other).to_string())],
        Err(e) => {
            *client = None;
            vec![failed(target, e.to_string())]
        }
    }
}

fn failed(target: &ProcessRef, error: String) -> Outcome {
    Outcome {
        target: target.clone(),
        result: Err(error),
    }
}

fn names(outcomes: &[Outcome]) -> String {
    match outcomes {
        [one] => format!("{} ({})", one.target.name, one.target.pid),
        many => {
            let __wtm_i18n_0 = &(many.len());
            crate::i18n::format("{0} processes", &[format!("{}", __wtm_i18n_0)])
        }
    }
}

pub fn describe(command: Command) -> String {
    match command {
        Command::Kill => crate::i18n::tr("End task").into(),
        Command::KillTree => crate::i18n::tr("End process tree").into(),
        Command::Suspend => crate::i18n::tr("Suspend").into(),
        Command::Resume => crate::i18n::tr("Resume").into(),
        Command::Priority(p) => crate::i18n::format("Priority {0}", &[format!("{:?}", p)]),
        Command::Affinity(mask) => crate::i18n::format("Affinity {0}", &[format!("{:#x}", mask)]),
        Command::AffinityTier(selection) => {
            let __wtm_i18n_0 = &(crate::i18n::tr(selection.label()));
            crate::i18n::format("Run on {0}", &[__wtm_i18n_0.to_string()])
        }
        Command::EcoQos(mode) => {
            crate::i18n::format("Efficiency mode {0}", &[format!("{:?}", mode)])
        }
        Command::Limit(l) => {
            let mut parts = Vec::new();
            if let Some(c) = l.cpu_percent {
                parts.push(crate::i18n::format(
                    "CPU ≤ {0}%",
                    &[crate::i18n::decimal(format!("{:.2}", c))],
                ));
            }
            if let Some(m) = l.memory_bytes {
                parts.push({
                    let __wtm_i18n_0 = &(crate::i18n::bytes(m as f64));
                    crate::i18n::format("memory ≤ {0}", std::slice::from_ref(__wtm_i18n_0))
                });
            }
            {
                let __wtm_i18n_0 = &(parts.join(", "));
                crate::i18n::format("Limit {0}", std::slice::from_ref(__wtm_i18n_0))
            }
        }
        Command::Unlimit => crate::i18n::tr("Remove limits").into(),
        Command::TrimMemory => crate::i18n::tr("Free memory").into(),
    }
}

type Fetched = (Option<Snapshot>, Status, Vec<Event>);

fn fetch(client: &mut Client, after: u64) -> io::Result<Fetched> {
    let snapshot = match client.call(&Request::Snapshot)? {
        Response::Snapshot(s) => Some(s),
        // The service has not sampled yet.
        Response::Error(_) => None,
        other => return Err(unexpected(other)),
    };
    let status = match client.call(&Request::Status)? {
        Response::Status(s) => s,
        other => return Err(unexpected(other)),
    };
    let events = match client.call(&Request::Events { after })? {
        Response::Events(e) => e,
        other => return Err(unexpected(other)),
    };
    Ok((snapshot, status, events))
}

/// Shows a local sample, or why sampling failed.
fn publish_local(data: &mut Data, sample: wtm_core::Result<Snapshot>) {
    data.mode = Mode::Local;
    data.status = None;
    match sample {
        Ok(s) => {
            publish(data, s);
        }
        Err(e) => {
            data.sample_error = Some(e.to_string());
        }
    }
}

/// Replaces the history with the service's recent points, oldest first.
fn fill_history(h: &mut History, points: &[wtm_ipc::SystemPoint]) {
    let points = &points[points.len().saturating_sub(HISTORY_LEN)..];
    let series = |f: fn(&wtm_ipc::SystemPoint) -> f32| points.iter().map(f).collect();
    h.times = points.iter().map(|p| p.at_ms).collect();
    h.cpu = series(|p| p.cpu);
    h.memory = series(|p| p.memory);
    h.gpu = series(|p| p.gpu);
    h.net_rx = series(|p| p.net_rx);
    h.net_tx = series(|p| p.net_tx);
    h.io_read = series(|p| p.io_read);
    h.io_write = series(|p| p.io_write);
    // The service keeps no device history: those graphs start now.
    h.devices.clear();
    h.top_cpu = points.iter().map(|_| None).collect();
    let recent = &points[points.len().saturating_sub(CORE_HISTORY_LEN)..];
    let cores = recent.last().map_or(0, |p| p.cores.len());
    h.cores = (0..cores)
        .map(|i| {
            recent
                .iter()
                .map(|p| p.cores.get(i).copied().unwrap_or_default())
                .collect()
        })
        .collect();
}

fn publish(data: &mut Data, snapshot: Snapshot) {
    publish_at(
        data,
        snapshot,
        Instant::now(),
        wtm_core::hardware::unix_ms(),
    );
}

fn publish_at(data: &mut Data, snapshot: Snapshot, now: Instant, unix_now: u64) {
    // The service answers from its latest sample; asked again before it
    // measures anew, it returns the same one, which adds nothing to graphs.
    let service_session = data.sampling_service_session();
    let new = snapshot.taken_at_ms == 0
        || data.sample_service_session != service_session
        || data
            .snapshot
            .as_ref()
            .is_none_or(|s| s.taken_at_ms != snapshot.taken_at_ms);
    data.sample_received_at = Some(now);
    if new || data.sample_measured_at.is_none() {
        data.sample_measured_at = Some(measured_at(now, unix_now, snapshot.taken_at_ms));
    }
    data.sample_service_session = service_session;
    data.sample_error = None;
    let at_ms = match snapshot.taken_at_ms {
        0 => unix_now,
        t => t,
    };
    let s = &snapshot.system;
    let mem = if s.memory_total > 0 {
        s.memory_used() as f32 / s.memory_total as f32 * 100.0
    } else {
        0.0
    };
    // The very first local sample has no interval and reads 0% everywhere.
    if snapshot.interval.is_some() && new {
        let battery = data.perf_facts.battery;
        let h = &mut data.history;
        h.times.push_back(at_ms);
        trim(&mut h.times, HISTORY_LEN);
        h.top_cpu.push_back(top_cpu(&snapshot.processes));
        // Aligned from the newest sample, whatever reset `times` before.
        trim(&mut h.top_cpu, h.times.len());
        while h.top_cpu.len() < h.times.len() {
            h.top_cpu.push_front(None);
        }
        for (series, value) in [
            (&mut h.cpu, s.cpu_percent),
            (&mut h.memory, mem),
            (&mut h.gpu, s.gpu_percent),
            (&mut h.net_rx, s.net_rx_rate as f32),
            (&mut h.net_tx, s.net_tx_rate as f32),
            (&mut h.io_read, s.io_read_rate as f32),
            (&mut h.io_write, s.io_write_rate as f32),
        ] {
            series.push_back(value);
            trim(series, HISTORY_LEN);
        }
        h.cores.resize_with(s.core_percent.len(), VecDeque::new);
        for (series, &load) in h.cores.iter_mut().zip(&s.core_percent) {
            series.push_back(load);
            trim(series, CORE_HISTORY_LEN);
        }
        let mut readings = crate::device_facts::readings(s);
        // In line with the samples: the battery is read by this window.
        if let Some(charge) = battery.and_then(|b| b.percent) {
            readings.push((
                crate::device_facts::BATTERY_CHARGE.to_owned(),
                f32::from(charge),
            ));
        }
        h.devices.record(h.times.len(), readings);
        // Read here, in this window, so it needs no service protocol change.
        let times = wtm_sys::system::per_cpu_times().unwrap_or_default();
        let secs = h
            .times
            .iter()
            .rev()
            .nth(1)
            .map_or(0.0, |before| at_ms.saturating_sub(*before) as f64 / 1000.0);
        data.perf_facts.breakdown = crate::device_facts::breakdown(&h.core_times, &times, secs);
        match kernel_percent(&h.core_times, &times).filter(|k| k.len() == s.core_percent.len()) {
            Some(kernel) => {
                h.core_kernel.resize_with(kernel.len(), VecDeque::new);
                for (series, value) in h.core_kernel.iter_mut().zip(kernel) {
                    series.push_back(value);
                    trim(series, CORE_HISTORY_LEN);
                }
            }
            // Another processor layout (or none yet): start over.
            None => h.core_kernel.clear(),
        }
        h.core_times = times;
        data.memory_composition = wtm_sys::memory::composition().ok();
        update_process_history(&mut data.process_history, &snapshot.processes, at_ms);
    }
    trim(&mut data.events, EVENTS_KEPT);
    update_command_lines(&mut data.command_lines, &snapshot.processes);
    update_image_paths(&mut data.image_paths, &snapshot.processes);
    forget_exited(&mut data.facts, &snapshot.processes);
    data.snapshot = Some(Arc::new(snapshot));
}

/// `taken_at_ms` (Unix milliseconds) on the monotonic clock, given that it
/// is `unix_now` at `now`; `now` when unknown or ahead of this clock.
fn measured_at(now: Instant, unix_now: u64, taken_at_ms: u64) -> Instant {
    if taken_at_ms == 0 {
        return now;
    }
    now.checked_sub(Duration::from_millis(unix_now.saturating_sub(taken_at_ms)))
        .unwrap_or(now)
}

fn set_update(data: &Mutex<Data>, state: UpdateState) {
    data.lock().unwrap_or_else(PoisonError::into_inner).update = state;
}

/// An update is being checked for or installed.
fn updating(data: &Mutex<Data>) -> bool {
    matches!(
        data.lock().unwrap_or_else(PoisonError::into_inner).update,
        UpdateState::Checking | UpdateState::Installing(_)
    )
}

/// Shows the outcome of a check, unless an install began while it ran.
fn finish_check(data: &Mutex<Data>, state: UpdateState) {
    let mut data = data.lock().unwrap_or_else(PoisonError::into_inner);
    if data.update == UpdateState::Checking {
        data.update = state;
    }
}

/// Shows the window above everything and keeps RustWTM responsive while
/// the machine is overloaded.
fn raise_window(window: isize) {
    let _ = control::set_own_priority(wtm_core::control::PriorityClass::High);
    if window != 0 {
        wtm_core::window::bring_to_front(window);
    }
}

fn calm_window(window: isize) {
    // Back to the standing priority set at startup, not below it.
    let _ = control::set_own_priority(wtm_core::control::PriorityClass::AboveNormal);
    if window != 0 {
        wtm_core::window::release_topmost(window);
    }
}

/// Appends the latest sample of every process and forgets exited ones.
fn update_process_history(
    histories: &mut ProcessHistories,
    procs: &[wtm_core::ProcessInfo],
    at_ms: u64,
) {
    let live: std::collections::HashSet<(u32, i64)> =
        procs.iter().map(|p| (p.pid, p.create_time)).collect();
    histories.retain(|k, _| live.contains(k));
    for p in procs {
        let h = histories.entry((p.pid, p.create_time)).or_default();
        h.times.push_back(at_ms);
        h.cpu.push_back(p.cpu_percent);
        h.memory.push_back(p.private_working_set as f32);
        h.disk_read.push_back(p.io_read_rate as f32);
        h.disk_write.push_back(p.io_write_rate as f32);
        h.net_rx.push_back(p.net_rx_rate as f32);
        h.net_tx.push_back(p.net_tx_rate as f32);
        h.gpu.push_back(p.gpu_percent);
        trim(&mut h.times, PROCESS_HISTORY_LEN);
        for series in h.series_mut() {
            trim(series, PROCESS_HISTORY_LEN);
        }
    }
}

/// The sampler used without the service. Started as administrator it also
/// counts network bytes per process (an ETW session that needs the rights).
fn local_sampler() -> Sampler {
    let mut sampler = Sampler::new();
    if wtm_core::launch::is_elevated() {
        wtm_core::stop_trace_orphans(wtm_core::GUI_NET_TRACE);
        let _ =
            sampler.enable_network_trace(&wtm_core::trace_session_name(wtm_core::GUI_NET_TRACE));
    }
    sampler
}

/// Who signed a file, remembered per path: the same system DLLs appear in
/// nearly every process.
fn cached_signature(path: &str) -> wtm_core::Signature {
    static CACHE: std::sync::LazyLock<
        Mutex<std::collections::HashMap<String, wtm_core::Signature>>,
    > = std::sync::LazyLock::new(Mutex::default);
    let key = path.to_lowercase();
    if let Some(s) = CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&key)
    {
        return s.clone();
    }
    let s = wtm_core::signature(path);
    CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(key, s.clone());
    s
}

/// How often the Network tab reads the firewall rules again.
const FIREWALL_REREAD: Duration = Duration::from_secs(60);

/// Programs blocked from the network, from the service when connected.
fn firewall_blocked(client: Option<&mut Client>) -> Result<Vec<String>, String> {
    match client {
        Some(c) => match c.call(&Request::FirewallBlocked) {
            Ok(Response::Blocked(list)) => Ok(list),
            Ok(other) => Err(unexpected(other).to_string()),
            Err(e) => Err(e.to_string()),
        },
        None => wtm_core::firewall::blocked().map_err(|e| e.to_string()),
    }
}

/// A wait chain analysis gives up after this long.
const WAIT_CHAIN_BUDGET: Duration = Duration::from_secs(15);

/// Processes with a not-responding window. Reads window state only.
fn hung_map() -> HungMap {
    wtm_core::hung_windows()
        .into_iter()
        .map(|w| (w.pid, w.title))
        .collect()
}

/// Command lines and image paths of processes not seen before. Each one is a
/// call into the process, so they are read without holding the data lock the
/// window needs for every frame.
#[derive(Debug, Default)]
struct Lookups {
    command_lines: Vec<((u32, i64), String)>,
    image_paths: Vec<((u32, i64), String)>,
    facts: Vec<((u32, i64), wtm_core::control::ProcessFacts)>,
}

impl Lookups {
    fn fetch(data: &Mutex<Data>, procs: &[wtm_core::ProcessInfo]) -> Self {
        let (known_lines, known_paths, known_facts): (
            std::collections::HashSet<_>,
            std::collections::HashSet<_>,
            std::collections::HashSet<_>,
        ) = {
            let d = data.lock().unwrap_or_else(PoisonError::into_inner);
            (
                d.command_lines.keys().copied().collect(),
                d.image_paths.keys().copied().collect(),
                d.facts.keys().copied().collect(),
            )
        };
        let mut lookups = Self::default();
        for p in procs {
            let key = (p.pid, p.create_time);
            let target = || ProcessRef::from(p);
            if !known_lines.contains(&key) {
                let line = control::command_line(&target()).unwrap_or_default();
                lookups.command_lines.push((key, line));
            }
            if !known_paths.contains(&key) {
                let path = control::image_path(&target()).unwrap_or_default();
                lookups.image_paths.push((key, path));
            }
            if !known_facts.contains(&key) {
                let facts = control::facts(&target()).unwrap_or_default();
                lookups.facts.push((key, facts));
            }
        }
        lookups
    }

    /// Stores the results; `publish` then finds every live process known.
    fn apply(self, data: &mut Data) {
        data.command_lines.extend(self.command_lines);
        data.image_paths.extend(self.image_paths);
        data.facts.extend(self.facts);
    }
}

/// Drops the facts of processes that are gone; new ones come from [`Lookups`].
fn forget_exited(cache: &mut FactsMap, procs: &[wtm_core::ProcessInfo]) {
    let live: std::collections::HashSet<(u32, i64)> =
        procs.iter().map(|p| (p.pid, p.create_time)).collect();
    cache.retain(|k, _| live.contains(k));
}

/// Reads the image path of every new process once.
fn update_image_paths(cache: &mut CommandLines, procs: &[wtm_core::ProcessInfo]) {
    let live: std::collections::HashSet<(u32, i64)> =
        procs.iter().map(|p| (p.pid, p.create_time)).collect();
    cache.retain(|k, _| live.contains(k));
    for p in procs {
        cache
            .entry((p.pid, p.create_time))
            .or_insert_with(|| control::image_path(&ProcessRef::from(p)).unwrap_or_default());
    }
}

/// Reads the GDI and USER objects of every process while the window shows
/// one of those columns; forgets them otherwise. Each process is opened for
/// a moment with query rights only, without holding the data lock.
fn refresh_gui_objects(data: &Mutex<Data>) {
    let keys: Vec<(u32, i64)> = {
        let mut d = data.lock().unwrap_or_else(PoisonError::into_inner);
        let wanted = wtm_core::hardware::unix_ms()
            .saturating_sub(d.gui_objects_wanted_ms.load(Ordering::Relaxed))
            < 5_000;
        let snapshot = d.snapshot.as_ref().filter(|_| wanted);
        let Some(snap) = snapshot else {
            d.gui_objects.clear();
            d.process_states.clear();
            return;
        };
        snap.processes
            .iter()
            .filter(|p| p.pid > 4)
            .take(8192)
            .map(|p| (p.pid, p.create_time))
            .collect()
    };
    let found: Vec<_> = keys
        .into_iter()
        .filter_map(|key| {
            let h = wtm_sys::control::ProcessHandle::open(key.0, wtm_sys::control::Access::QUERY)
                .ok()?;
            let state = (h.io_priority().ok(), h.eco_qos().ok());
            Some((key, h.gui_objects(), state))
        })
        .collect();
    let mut d = data.lock().unwrap_or_else(PoisonError::into_inner);
    d.gui_objects = found.iter().map(|(key, gui, _)| (*key, *gui)).collect();
    d.process_states = found
        .into_iter()
        .map(|(key, _, state)| (key, state))
        .collect();
}

/// Whether to open a running program's file. From a network or removable drive
/// only when this account runs it (`own`): opening a file on another computer
/// signs in there, which this account then did already. Another account's
/// program must not bring this one to its server.
fn readable(path: &str, own: &std::collections::HashSet<String>) -> bool {
    wtm_sys::volumes::stays_on_fixed_drives(path)
        || !wtm_sys::volumes::on_fixed_drive(path) && own.contains(path)
}

/// The programs that this window's own account runs.
fn own_programs(data: &Data) -> std::collections::HashSet<String> {
    let user = |key| data.facts.get(key).and_then(|f| f.user.as_deref());
    let me = std::process::id();
    let Some(own) = data.facts.keys().find(|k| k.0 == me).and_then(user) else {
        return Default::default();
    };
    data.image_paths
        .iter()
        .filter(|(key, _)| user(key) == Some(own))
        .map(|(_, path)| path.clone())
        .collect()
}

/// Extracts the icons of image paths seen for the first time. Runs without
/// holding the data lock: icon extraction touches the disk.
fn refresh_icons(data: &Mutex<Data>) {
    let (missing_icons, missing_descriptions, own): (Vec<_>, Vec<_>, _) = {
        let mut d = data.lock().unwrap_or_else(PoisonError::into_inner);
        let own = own_programs(&d);
        let Data {
            image_paths,
            descriptions,
            versions,
            publishers,
            icons,
            ..
        } = &mut *d;
        let mut paths: Vec<_> = image_paths.values().filter(|p| !p.is_empty()).collect();
        paths.sort();
        paths.dedup();
        descriptions.retain(|path, _| paths.binary_search(&path).is_ok());
        versions.retain(|path, _| paths.binary_search(&path).is_ok());
        publishers.retain(|path, _| paths.binary_search(&path).is_ok());
        let description_budget = 4096usize.saturating_sub(descriptions.len()).min(32);
        let pending_descriptions = paths
            .iter()
            .copied()
            .filter(|p| !descriptions.contains_key(*p))
            .take(description_budget)
            .cloned()
            .collect();
        let pending_icons = paths
            .into_iter()
            .filter(|p| !icons.contains_key(*p))
            .cloned()
            .collect();
        (pending_icons, pending_descriptions, own)
    };
    if missing_icons.is_empty() && missing_descriptions.is_empty() {
        return;
    }
    let found: Vec<_> = missing_icons
        .into_iter()
        .map(|p| {
            let icon = readable(&p, &own)
                .then(|| wtm_core::small_icon(&p))
                .flatten();
            let icon = icon.map(Arc::new);
            (p, icon)
        })
        .collect();
    let mut publishers = Vec::with_capacity(missing_descriptions.len());
    let (descriptions, versions): (Vec<_>, Vec<_>) = missing_descriptions
        .into_iter()
        .map(|path: String| {
            let m = if readable(&path, &own) {
                wtm_sys::image_metadata::metadata(&path)
            } else {
                Default::default()
            };
            publishers.push((path.clone(), m.company));
            ((path.clone(), m.description), (path, m.version))
        })
        .unzip();
    let mut data = data.lock().unwrap_or_else(PoisonError::into_inner);
    data.icons.extend(found);
    if descriptions.iter().any(|(_, name)| name.is_some())
        || versions.iter().any(|(_, v)| v.is_some())
    {
        data.revision = data.revision.wrapping_add(1);
    }
    data.descriptions.extend(descriptions);
    data.versions.extend(versions);
    data.publishers.extend(publishers);
}

/// Reads the command line of every new process once; a process's command
/// line never changes. Exited processes are forgotten.
fn update_command_lines(cache: &mut CommandLines, procs: &[wtm_core::ProcessInfo]) {
    let live: std::collections::HashSet<(u32, i64)> =
        procs.iter().map(|p| (p.pid, p.create_time)).collect();
    cache.retain(|k, _| live.contains(k));
    for p in procs {
        cache
            .entry((p.pid, p.create_time))
            .or_insert_with(|| control::command_line(&ProcessRef::from(p)).unwrap_or_default());
    }
}

fn trim<T>(q: &mut VecDeque<T>, max: usize) {
    while q.len() > max {
        q.pop_front();
    }
}

fn notification(e: &Event) -> notify_rust::Notification {
    let title = match (&e.name, e.pid) {
        (Some(name), Some(pid)) => format!("RustWTM: {name} ({pid})"),
        _ => "RustWTM".to_owned(),
    };
    notify_rust::Notification::new()
        .app_id(APP_ID)
        .appname("RustWTM")
        .summary(&title)
        .body(&crate::i18n::message(&e.message))
        .finalize()
}

fn notify(e: &Event) {
    let _ = notification(e).show();
}

/// Tells what became of the update the last RustWTM started: in the status
/// bar and, from this window, in Events. The text is English, translated
/// when shown, as the service's events are.
pub fn tell_update(
    data: &mut Data,
    version: wtm_core::update::Version,
    outcome: wtm_core::update::Outcome,
) {
    use wtm_core::update::Outcome;
    let (a, b, c) = version;
    let v = format!("{a}.{b}.{c}");
    let (level, message) = match outcome {
        Outcome::Installed => (
            EventLevel::Info,
            format!("The update to {v} was installed."),
        ),
        Outcome::RestartNeeded => (
            EventLevel::Info,
            format!("The update to {v} was installed; restart Windows to finish it."),
        ),
        Outcome::Cancelled => (EventLevel::Warn, format!("The update to {v} was canceled.")),
        Outcome::ChecksumChanged => (
            EventLevel::Error,
            format!(
                "The update to {v} was stopped: the installer changed after it was checked. \
                 Nothing was installed."
            ),
        ),
        Outcome::WrongPublisher => (
            EventLevel::Error,
            format!(
                "The update to {v} was stopped: the installer is not signed by this RustWTM's \
                 publisher. Nothing was installed; download it from the release page instead."
            ),
        ),
        Outcome::InstallerFailed(code) => (
            EventLevel::Error,
            format!("The installer of {v} failed with code {code}."),
        ),
        Outcome::NotStarted(code) => (
            EventLevel::Error,
            format!("The update to {v} could not start (Windows error {code})."),
        ),
    };
    data.events.push_back(Event {
        id: 0,
        unix_ms: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64),
        level,
        pid: None,
        name: None,
        message: message.clone(),
        notify: false,
    });
    trim(&mut data.events, EVENTS_KEPT);
    data.message = Some((level, message));
}

/// Shows container notices while the tray menu's Notifications is checked.
fn container_toast(
    notifications: Arc<AtomicBool>,
    notify: fn(&Event),
) -> impl Fn(&crate::container_alerts::Notice) + Send + Sync + 'static {
    move |notice| {
        if notifications.load(Ordering::Relaxed) {
            notify(&container_event(notice));
        }
    }
}

/// A container notice as a notification; its text is already translated.
fn container_event(notice: &crate::container_alerts::Notice) -> Event {
    Event {
        id: 0,
        unix_ms: 0,
        level: notice.level(),
        pid: None,
        name: None,
        message: notice.text(),
        notify: true,
    }
}

/// The toast shown when Windows starts us instead of a blocked program.
pub fn blocked_notification(name: &str) -> notify_rust::Notification {
    notify_rust::Notification::new()
        .app_id(APP_ID)
        .appname("RustWTM")
        .summary(crate::i18n::tr("Program blocked"))
        .body(&{ crate::i18n::format("RustWTM prevented {0} from starting.", &[name.to_string()]) })
        .finalize()
}

pub fn notify_blocked(name: &str) {
    let _ = blocked_notification(name).show();
}

/// Opens Explorer with `path` (a file or a folder) selected.
pub fn reveal(path: &std::path::Path) -> io::Result<()> {
    open_location(&path.display().to_string())
}

/// Opens Explorer with `path` selected.
fn open_location(path: &str) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    // Explorer parses its own command line and needs the path quoted.
    std::process::Command::new("explorer.exe")
        .raw_arg(format!("/select,\"{path}\""))
        .spawn()
        .map(drop)
}

/// AppUserModelID used for toast notifications.
const APP_ID: &str = "RustWTM.TaskManager";

/// Registers the AppUserModelID under HKCU so notifications show "RustWTM"
/// as their source. Per-user, no elevation needed; failures are harmless.
pub fn register_app_id() {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;
    let path = format!(r"Software\Classes\AppUserModelId\{APP_ID}");
    if let Ok((key, _)) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(path) {
        let _ = key.set_value("DisplayName", &"RustWTM");
    }
}

/// Includes the privileged logon-task preference as well as the ordinary Run entry.
pub fn autostart_enabled() -> bool {
    wtm_core::gui_startup::settings().autostart
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gui_objects_are_read_only_while_their_column_is_shown() {
        let mut snap = crate::ui_tests::snapshot();
        // This test process, which can always be opened.
        snap.processes[2].pid = std::process::id();
        let me = (snap.processes[2].pid, snap.processes[2].create_time);
        let data = Mutex::new(Data {
            snapshot: Some(std::sync::Arc::new(snap)),
            ..Data::default()
        });
        // Not asked for: nothing is read.
        refresh_gui_objects(&data);
        assert!(data.lock().unwrap().gui_objects.is_empty());
        // Asked for: every process that can be opened.
        data.lock()
            .unwrap()
            .gui_objects_wanted_ms
            .store(wtm_core::hardware::unix_ms(), Ordering::Relaxed);
        refresh_gui_objects(&data);
        assert!(data.lock().unwrap().gui_objects.contains_key(&me));
        let state = data.lock().unwrap().process_states.get(&me).copied();
        assert!(matches!(state, Some((Some(_), Some(_)))), "{state:?}");
        // No longer shown: forgotten.
        data.lock()
            .unwrap()
            .gui_objects_wanted_ms
            .store(0, Ordering::Relaxed);
        refresh_gui_objects(&data);
        assert!(data.lock().unwrap().gui_objects.is_empty());
        assert!(data.lock().unwrap().process_states.is_empty());
    }
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command as Proc, Stdio};

    use wtm_core::control::Limits;
    use wtm_ipc::{PROTOCOL_VERSION, read_frame, write_frame};

    struct Guard(Child);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn spawn() -> Guard {
        let g = Guard(
            Proc::new("cmd.exe")
                .raw_arg("/d /c ping -n 60 127.0.0.1")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        std::thread::sleep(Duration::from_millis(200));
        g
    }

    #[test]
    fn closing_the_window_ends_its_worker() {
        let (tx, rx) = mpsc::channel::<UiCommand>();
        let ended = Arc::new(AtomicBool::new(false));
        let flag = ended.clone();
        let worker = std::thread::spawn(move || {
            // Like `Worker::run`: serve until the window hangs up.
            while rx.recv().is_ok() {}
            std::thread::sleep(Duration::from_millis(50));
            flag.store(true, Ordering::SeqCst);
        });
        let backend = Backend {
            data: Arc::new(Mutex::new(Data::default())),
            tx,
            notifications: Arc::new(AtomicBool::new(true)),
            window: Arc::new(AtomicIsize::new(0)),
            docker: crate::docker_worker::DockerWorker::offline(),
            worker: Some(worker),
        };
        backend.send(UiCommand::RestoreFrequency);
        drop(backend);
        assert!(ended.load(Ordering::SeqCst), "the worker finished first");
    }

    fn worker() -> Worker {
        Worker {
            local_hardware: None,
            temperatures_at: None,
            startup_impact_at: None,
            firewall_at: None,
            threads: Default::default(),
            data: Arc::new(Mutex::new(Data::default())),
            ctx: egui::Context::default(),
            notifications: Arc::new(AtomicBool::new(false)),
            window: Arc::new(AtomicIsize::new(0)),
            raise: |_| {},
            calm: |_| {},
            last_cpu_observation: None,
            updater: Updater {
                latest: || Err("offline".into()),
                download: |_, _| Err("offline".into()),
                install: |_, _, _| Err("offline".into()),
            },
            client: None,
            pipe: String::new(),
            // Never try the real service pipe from tests.
            next_connect: Instant::now() + Duration::from_secs(3600),
            last_event: 0,
            backlog_pending: true,
            // Not called while `notifications` is off.
            notify,
            open: |_| Ok(()),
            launch: |_, _| Ok(()),
            restart: || Ok(()),
            restart_explorer: || Ok(wtm_sys::explorer::Restarted::Closed),
            native_task_manager: || Ok(()),
            foreground: || None,
            sampler: Sampler::new(),
            disk_trace: None,
            limiter: Limiter::new(),
            controls: None,
            sampler_paused: false,
            facts: crate::device_facts::Collector::default(),
            program_marks: Default::default(),
        }
    }

    fn target_of(w: &Worker, pid: u32) -> ProcessRef {
        let data = w.data();
        let snap = data.snapshot.as_ref().unwrap();
        ProcessRef::from(snap.processes.iter().find(|p| p.pid == pid).unwrap())
    }

    fn message(w: &Worker) -> (EventLevel, String) {
        w.data().message.take().unwrap()
    }

    #[test]
    fn process_history_follows_running_processes() {
        let mut h = ProcessHistories::new();
        let mut a = crate::ui_tests::proc(10, 0, "a.exe", 5.0);
        let b = crate::ui_tests::proc(11, 0, "b.exe", 1.0);
        for i in 0..PROCESS_HISTORY_LEN + 5 {
            a.cpu_percent = i as f32;
            update_process_history(&mut h, &[a.clone(), b.clone()], i as u64 * 1000);
        }
        let ha = &h[&(10, a.create_time)];
        assert_eq!(ha.cpu.len(), PROCESS_HISTORY_LEN);
        assert_eq!(ha.times.len(), PROCESS_HISTORY_LEN);
        assert_eq!(
            ha.times.back(),
            Some(&((PROCESS_HISTORY_LEN + 4) as u64 * 1000))
        );
        assert_eq!(ha.cpu.back(), Some(&((PROCESS_HISTORY_LEN + 4) as f32)));
        assert_eq!(ha.memory.len(), PROCESS_HISTORY_LEN);
        for series in [
            &ha.disk_read,
            &ha.disk_write,
            &ha.net_rx,
            &ha.net_tx,
            &ha.gpu,
        ] {
            assert_eq!(series.len(), PROCESS_HISTORY_LEN);
        }
        // b exits.
        update_process_history(&mut h, &[a.clone()], 0);
        assert_eq!(h.len(), 1);
    }

    #[test]
    fn a_sample_received_again_adds_no_point_and_keeps_its_age() {
        let mut d = Data::default();
        let measured = wtm_core::hardware::unix_ms() - 30_000;
        let sample = |taken_at_ms, cpu| Snapshot {
            interval: Some(Duration::from_secs(2)),
            taken_at_ms,
            system: wtm_core::SystemStats {
                cpu_percent: cpu,
                ..Default::default()
            },
            ..crate::ui_tests::snapshot()
        };
        publish(&mut d, sample(measured, 10.0));
        publish(&mut d, sample(measured, 10.0));
        assert_eq!(d.history.cpu, [10.0]);
        assert_eq!(d.history.times, [measured]);
        // Received just now, measured half a minute ago: out of date.
        let now = Instant::now();
        assert!(d.sample_received_at.unwrap() <= now);
        assert!(matches!(
            d.sample_freshness(now),
            SampleFreshness::Stale(Some(age)) if age >= Duration::from_secs(29)
        ));

        publish(&mut d, sample(measured + 2000, 20.0));
        assert_eq!(d.history.cpu, [10.0, 20.0]);
        assert_eq!(d.history.times, [measured, measured + 2000]);
    }

    #[test]
    fn measurement_times_map_onto_the_monotonic_clock() {
        let now = Instant::now();
        assert_eq!(measured_at(now, 10_000, 0), now, "unknown");
        assert_eq!(measured_at(now, 10_000, 12_000), now, "clock behind");
        assert_eq!(
            now.duration_since(measured_at(now, 10_000, 7_500)),
            Duration::from_millis(2500)
        );
    }

    #[test]
    fn running_services_are_grouped_by_their_host_process() {
        let service = |name: &str, display: &str, pid| ServiceEntry {
            name: name.into(),
            display_name: display.into(),
            state: wtm_sys::services::ServiceState::Running,
            pid,
            start_type: None,
            binary_path: None,
            account: None,
        };
        let hosted = hosted_services(&[
            service("RpcSs", "Remote Procedure Call", 900),
            service("DcomLaunch", "DCOM Server", 900),
            service("Spooler", "", 1200),
            service("Stopped", "Stopped one", 0),
        ]);
        assert_eq!(hosted[&900], ["DCOM Server", "Remote Procedure Call"]);
        assert_eq!(
            hosted[&1200],
            ["Spooler"],
            "the key name stands in for a missing display name"
        );
        assert!(!hosted.contains_key(&0));
    }

    #[test]
    fn history_is_filled_from_the_services_recent_points() {
        let point = |i: usize| wtm_ipc::SystemPoint {
            at_ms: i as u64 * 2000,
            cpu: i as f32,
            memory: 1.0,
            gpu: 2.0,
            net_rx: 3.0,
            net_tx: 4.0,
            io_read: 5.0,
            io_write: 6.0,
            cores: vec![i as f32; 2],
        };
        let mut h = History::default();
        fill_history(
            &mut h,
            &(0..HISTORY_LEN + 10).map(point).collect::<Vec<_>>(),
        );
        assert_eq!(h.cpu.len(), HISTORY_LEN);
        assert_eq!(h.cpu.front(), Some(&10.0), "the oldest are dropped");
        assert_eq!(h.times.len(), HISTORY_LEN);
        assert_eq!(h.times.front(), Some(&20_000), "times match the points");
        assert_eq!((h.net_tx[0], h.io_write[0]), (4.0, 6.0));
        assert_eq!(h.cores.len(), 2);
        assert_eq!(h.cores[1].len(), CORE_HISTORY_LEN);
        assert_eq!(h.cores[1].back(), Some(&((HISTORY_LEN + 9) as f32)));
        fill_history(&mut h, &[]);
        assert!(h.cpu.is_empty() && h.cores.is_empty());
    }

    fn top_cpu_sample(at_ms: u64, processes: Vec<wtm_core::ProcessInfo>) -> Snapshot {
        Snapshot {
            taken_at_ms: at_ms,
            processes,
            ..crate::ui_tests::snapshot()
        }
    }

    #[test]
    fn each_sample_records_its_busiest_process() {
        use crate::ui_tests::proc;
        let mut d = Data::default();
        let t = Instant::now();
        let busy = vec![
            proc(0, 0, "System Idle Process", 80.0),
            proc(10, 0, "a.exe", 5.0),
            proc(20, 0, "b.exe", 15.0),
        ];
        publish_at(&mut d, top_cpu_sample(1_000, busy), t, 1_000);
        let idle = vec![
            proc(0, 0, "System Idle Process", 99.0),
            proc(10, 0, "a.exe", 0.0),
        ];
        publish_at(&mut d, top_cpu_sample(2_000, idle.clone()), t, 2_000);
        // The same sample again from the service cache adds no point.
        publish_at(&mut d, top_cpu_sample(2_000, idle), t, 2_500);
        let h = &d.history;
        assert_eq!(h.times.len(), 2);
        assert_eq!(
            h.top_cpu_at(0),
            Some(&TopProcess {
                name: "b.exe".into(),
                cpu: 15.0
            })
        );
        assert_eq!(h.top_cpu_at(1), None, "nothing but idle");

        // Points sent by the service carry no processes.
        let point = |at_ms| wtm_ipc::SystemPoint {
            at_ms,
            cpu: 50.0,
            memory: 0.0,
            gpu: 0.0,
            net_rx: 0.0,
            net_tx: 0.0,
            io_read: 0.0,
            io_write: 0.0,
            cores: Vec::new(),
        };
        let mut d = Data::default();
        fill_history(&mut d.history, &[point(1_000), point(2_000)]);
        assert_eq!(d.history.top_cpu.len(), 2);
        assert_eq!(d.history.top_cpu_at(1), None);
        let busy = vec![proc(30, 0, "c.exe", 40.0)];
        publish_at(&mut d, top_cpu_sample(3_000, busy), t, 3_000);
        assert_eq!(
            d.history.top_cpu_at(2).map(|p| p.name.as_str()),
            Some("c.exe")
        );

        // A history reset elsewhere keeps the newest sample aligned.
        d.history.times.clear();
        publish_at(
            &mut d,
            top_cpu_sample(4_000, vec![proc(40, 0, "d.exe", 9.0)]),
            t,
            4_000,
        );
        assert_eq!(d.history.top_cpu.len(), d.history.times.len());
        assert_eq!(
            d.history.top_cpu_at(0).map(|p| p.name.as_str()),
            Some("d.exe")
        );
    }

    #[test]
    fn a_notify_command_shows_its_text_as_a_notification() {
        static SHOWN: AtomicIsize = AtomicIsize::new(0);
        let mut w = worker();
        w.notify = |e| {
            assert_eq!(e.message, "Freed 1.0 GiB of memory from 12 apps");
            assert_eq!(e.level, EventLevel::Info);
            assert!(e.notify && e.pid.is_none());
            SHOWN.fetch_add(1, Ordering::Relaxed);
        };
        w.handle(UiCommand::Notify(
            EventLevel::Info,
            "Freed 1.0 GiB of memory from 12 apps".into(),
        ));
        assert_eq!(SHOWN.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn watched_processes_are_announced_once_when_they_exit() {
        static EXITED: AtomicIsize = AtomicIsize::new(0);
        let mut w = worker();
        w.notify = |e| {
            assert!(e.message.starts_with("b.exe has exited"), "{}", e.message);
            EXITED.fetch_add(1, Ordering::Relaxed);
        };
        let a = crate::ui_tests::proc(10, 0, "a.exe", 5.0);
        let b = crate::ui_tests::proc(11, 0, "b.exe", 1.0);
        let snapshot = |procs: Vec<wtm_core::ProcessInfo>| {
            Some(Arc::new(Snapshot {
                interval: None,
                system: wtm_core::SystemStats::default(),
                processes: procs,
                net_traced: false,
                taken_at_ms: 0,
            }))
        };
        w.data().snapshot = snapshot(vec![a.clone(), b.clone()]);
        w.handle(UiCommand::WatchExit(ProcessRef::from(&a)));
        w.handle(UiCommand::WatchExit(ProcessRef::from(&b)));
        assert!(message(&w).1.contains("notified when b.exe (11) exits"));
        w.check_exits();
        assert_eq!(EXITED.load(Ordering::Relaxed), 0, "both still run");

        w.data().snapshot = snapshot(vec![a.clone()]);
        w.check_exits();
        w.check_exits();
        assert_eq!(EXITED.load(Ordering::Relaxed), 1);
        assert_eq!(w.data().exit_watches.len(), 1, "a.exe is still watched");
        w.handle(UiCommand::WatchExit(ProcessRef::from(&a)));
        assert!(
            w.data().exit_watches.is_empty(),
            "a second request stops watching"
        );
        assert_eq!(message(&w).1, "No longer watching a.exe");
    }

    fn cached_cpu_watch(second_unix_secs: u64, session_change: u64) -> (Duration, bool) {
        let mut w = worker();
        let t = Instant::now();
        let mut snap = crate::ui_tests::snapshot();
        snap.taken_at_ms = 10_000_000;
        snap.system.cpu_percent = 99.0;
        {
            let mut d = w.data();
            d.mode = Mode::Service {
                admin: false,
                verified: true,
            };
            d.service_session = 1;
            d.alert_watch.settings.seconds = 2;
            publish_at(&mut d, snap.clone(), t, 10_000_000);
        }
        w.watch_cpu_at(t);
        let later = t + Duration::from_secs(2);
        {
            let mut d = w.data();
            d.service_session += session_change;
            publish_at(&mut d, snap, later, second_unix_secs * 1000);
        }
        w.watch_cpu_at(later);
        let data = w.data();
        (
            data.sample_measured_at
                .unwrap()
                .saturating_duration_since(t),
            data.alert_watch.active.is_some(),
        )
    }

    fn observe_test_cpu(w: &mut Worker, at: Instant, cpu: f32) {
        let mut snap = crate::ui_tests::snapshot();
        snap.system.cpu_percent = cpu;
        let mut d = w.data();
        d.snapshot = Some(Arc::new(snap));
        d.sample_measured_at = Some(at);
        drop(d);
        w.watch_cpu_at(at);
    }

    fn discontinuous_cpu_watches(t: Instant) -> (bool, bool) {
        let mut gap = worker();
        gap.data().alert_watch.settings.seconds = 2;
        observe_test_cpu(&mut gap, t, 99.0);
        observe_test_cpu(&mut gap, t + Duration::from_secs(5), 99.0);

        let mut switched = worker();
        switched.data().alert_watch.settings.seconds = 2;
        switched.data().mode = Mode::Local;
        observe_test_cpu(&mut switched, t, 99.0);
        {
            let mut d = switched.data();
            d.mode = Mode::Service {
                admin: false,
                verified: true,
            };
            d.service_session = 1;
        }
        observe_test_cpu(&mut switched, t + Duration::from_secs(2), 99.0);
        let gap_fired = gap.data().alert_watch.active.is_some();
        let switched_fired = switched.data().alert_watch.active.is_some();
        (gap_fired, switched_fired)
    }

    #[test]
    fn cpu_sample_continuity_preserves_cached_measurement_during_clock_adjustment() {
        assert_eq!(cached_cpu_watch(10_000, 0), (Duration::ZERO, false));
    }

    #[test]
    fn cpu_sample_continuity_restarts_after_gaps_and_source_changes() {
        assert_eq!(discontinuous_cpu_watches(Instant::now()), (false, false));
    }

    fn publish_test_cpu(w: &mut Worker, snapshot: Snapshot, received: Instant, wall_ms: u64) {
        publish_at(&mut w.data(), snapshot, received, wall_ms);
        w.watch_cpu_at(received);
    }

    fn cpu_failure_replay(t: Instant, replay: bool) -> Worker {
        let mut w = worker();
        let mut snap = crate::ui_tests::snapshot();
        snap.taken_at_ms = 10_000;
        snap.system.cpu_percent = 99.0;
        {
            let mut d = w.data();
            d.mode = Mode::Service {
                admin: false,
                verified: true,
            };
            d.service_session = 1;
            d.alert_watch.settings.seconds = 3;
        }
        publish_test_cpu(&mut w, snap.clone(), t, 10_000);
        w.data().sample_error = Some("injected sampling failure".into());
        w.watch_cpu_at(t + Duration::from_secs(1));
        if replay {
            publish_test_cpu(&mut w, snap.clone(), t + Duration::from_secs(2), 12_000);
        }
        snap.taken_at_ms = 13_000;
        publish_test_cpu(&mut w, snap, t + Duration::from_secs(3), 13_000);
        w
    }

    #[test]
    fn cpu_sample_replay_does_not_resume_the_overload_streak() {
        let w = cpu_failure_replay(Instant::now(), true);
        assert!(w.data().alert_watch.active.is_none());
    }

    #[test]
    fn repeated_cpu_samples_and_monitoring_gaps_do_not_sustain_an_alert() {
        let mut w = worker();
        let t = Instant::now();
        let mut snap = crate::ui_tests::snapshot();
        snap.system.cpu_percent = 99.0;
        {
            let mut d = w.data();
            d.snapshot = Some(Arc::new(snap));
            d.alert_watch.settings.seconds = 2;
            d.sample_measured_at = Some(t);
        }
        w.watch_cpu_at(t);
        // Mapping a service timestamp onto our clock can move slightly back
        // after a wall-clock correction; it must not panic or add duration.
        w.data().sample_measured_at = Some(t - Duration::from_secs(1));
        w.watch_cpu_at(t + Duration::from_secs(1));
        w.data().sample_measured_at = Some(t);
        w.watch_cpu_at(t + Duration::from_secs(3));
        assert!(
            w.data().alert_watch.active.is_none(),
            "cached sample does not sustain overload"
        );
        w.data().sample_error = Some("injected sampling failure".into());
        w.watch_cpu_at(t + Duration::from_secs(4));
        {
            let mut d = w.data();
            d.sample_error = None;
            d.sample_measured_at = Some(t + Duration::from_secs(5));
        }
        w.watch_cpu_at(t + Duration::from_secs(5));
        assert!(
            w.data().alert_watch.active.is_none(),
            "recovery starts a new observation"
        );
        w.data().sample_measured_at = Some(t + Duration::from_secs(7));
        w.watch_cpu_at(t + Duration::from_secs(7));
        assert!(
            w.data().alert_watch.active.is_some(),
            "control: new sustained samples raise alert"
        );
    }

    #[test]
    fn stale_cpu_samples_do_not_raise_an_overload_alert() {
        let mut w = worker();
        let now = Instant::now();
        let mut snap = crate::ui_tests::snapshot();
        snap.system.cpu_percent = 99.0;
        {
            let mut d = w.data();
            d.snapshot = Some(Arc::new(snap));
            d.sample_measured_at = Some(now - Duration::from_secs(60));
            d.sample_received_at = Some(now);
            d.alert_watch.settings.seconds = 0;
        }
        w.watch_cpu();
        assert!(
            w.data().alert_watch.active.is_none(),
            "stale CPU is not current overload"
        );
        // Control: the same load from a current measurement does raise it.
        w.data().sample_measured_at = Some(Instant::now());
        w.watch_cpu();
        assert!(w.data().alert_watch.active.is_some());
    }

    #[test]
    fn container_notifications_follow_the_tray_switch() {
        static SHOWN: AtomicIsize = AtomicIsize::new(0);
        fn count(e: &Event) {
            assert_eq!(e.message, "web: CPU use is back below the limit.");
            SHOWN.fetch_add(1, Ordering::SeqCst);
        }
        let notifications = Arc::new(AtomicBool::new(false));
        let toast = container_toast(notifications.clone(), count);
        let notice = crate::container_alerts::Notice {
            at: std::time::SystemTime::now(),
            name: "web".into(),
            kind: crate::container_alerts::Kind::Back(crate::container_alerts::Resource::Cpu),
        };
        toast(&notice);
        assert_eq!(SHOWN.load(Ordering::SeqCst), 0, "silenced from the tray");
        notifications.store(true, Ordering::Relaxed);
        toast(&notice);
        assert_eq!(SHOWN.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn hot_devices_are_notified_from_the_latest_reading() {
        use wtm_core::hardware::{HardwareReport, Sensor, SensorKind};
        static SHOWN: AtomicIsize = AtomicIsize::new(0);
        fn count(e: &Event) {
            assert!(e.message.contains(" is running hot: 99 °C."), "{e:?}");
            SHOWN.fetch_add(1, Ordering::SeqCst);
        }
        let mut w = worker();
        w.notify = count;
        let now = Instant::now();
        let mut read = |ms: u64, drives: usize, on: bool| {
            w.notifications.store(on, Ordering::Relaxed);
            {
                let mut data = w.data();
                data.temperature_alerts = Default::default();
                data.temperature_alerts.settings.enabled = true;
                data.temperature_alerts.settings.seconds = 0;
                data.hardware = HardwareReport {
                    sampled_at_ms: ms,
                    sensors: (0..drives)
                        .map(|i| Sensor {
                            id: format!("/nvme/{i}/temperature/0"),
                            device: "Drive".into(),
                            name: "Composite Temperature".into(),
                            kind: SensorKind::Temperature,
                            value: Some(99.0),
                        })
                        .collect(),
                    ..Default::default()
                };
            }
            w.watch_temperatures(now, ms);
            let listed = w.data().temperature_alerts.notices.len();
            (listed, SHOWN.swap(0, Ordering::SeqCst))
        };
        assert_eq!(read(1_000, 1, true), (1, 1));
        assert_eq!(read(2_000, 1, false), (1, 0), "silenced from the tray");
        assert_eq!(read(3_000, 5, true), (5, 3), "the others are only listed");
    }

    #[derive(Clone, Copy)]
    enum AlertTestAction {
        Close,
        Snooze,
        Hold,
    }

    fn alert_test_command(started: Instant, action: AlertTestAction) -> UiCommand {
        match action {
            AlertTestAction::Close => {
                UiCommand::CloseAlert(started, crate::alert::QUIET_AFTER_CLOSE)
            }
            AlertTestAction::Snooze => UiCommand::CloseAlert(started, crate::alert::SNOOZE),
            AlertTestAction::Hold => UiCommand::HoldAlert(started),
        }
    }

    fn run_delayed_alert_action(
        t: Instant,
        action: AlertTestAction,
        replace: bool,
    ) -> (bool, bool) {
        let mut w = worker();
        let (send, receive) = mpsc::channel();
        {
            let mut d = w.data();
            let watch = &mut d.alert_watch;
            watch.settings.seconds = 0;
            assert!(watch.update(t, 99.0));
            send.send(alert_test_command(watch.active.unwrap().started, action))
                .unwrap();
            if replace {
                let normal = t + Duration::from_secs(1);
                watch.update(normal, 40.0);
                let auto_close = normal + crate::alert::AUTO_CLOSE;
                watch.update(auto_close, 40.0);
                assert!(watch.active.is_none());
                assert!(watch.update(auto_close + crate::alert::QUIET_AFTER_CLOSE, 99.0));
            }
        }
        w.handle(receive.try_recv().unwrap());
        let d = w.data();
        (d.alert_watch.active.is_none(), d.alert_watch.held)
    }

    #[test]
    fn cpu_alert_commands_do_not_mutate_a_replacement_alert() {
        use AlertTestAction::{Close, Hold, Snooze};
        let t = Instant::now();
        for action in [Close, Snooze, Hold] {
            assert_eq!(run_delayed_alert_action(t, action, true), (false, false));
        }
    }

    #[test]
    fn an_overload_raises_the_window_and_closing_calms_it() {
        static RAISED: AtomicIsize = AtomicIsize::new(0);
        static CALMED: AtomicIsize = AtomicIsize::new(0);
        let mut w = worker();
        w.window.store(42, Ordering::Relaxed);
        w.raise = |h| RAISED.store(h, Ordering::Relaxed);
        w.calm = |h| CALMED.store(h, Ordering::Relaxed);
        w.data().alert_watch.settings.seconds = 0;

        // No snapshot yet, then a first one without an interval: nothing.
        w.watch_cpu();
        let mut snap = crate::ui_tests::snapshot();
        snap.interval = None;
        snap.system.cpu_percent = 99.0;
        w.data().snapshot = Some(Arc::new(snap.clone()));
        w.watch_cpu();
        assert_eq!(RAISED.load(Ordering::Relaxed), 0);

        snap.interval = Some(Duration::from_secs(1));
        w.data().snapshot = Some(Arc::new(snap));
        w.data().sample_received_at = Some(Instant::now());
        w.watch_cpu();
        assert_eq!(RAISED.load(Ordering::Relaxed), 42);
        assert_eq!(w.data().alert_watch.active.map(|a| a.cpu), Some(99.0));

        let started = w.data().alert_watch.active.unwrap().started;
        w.handle(UiCommand::CloseAlert(started, Duration::from_secs(60)));
        assert!(w.data().alert_watch.active.is_none());
        assert_eq!(CALMED.load(Ordering::Relaxed), 42);
        // Quiet now, even though the load is still high.
        RAISED.store(0, Ordering::Relaxed);
        w.watch_cpu();
        assert_eq!(RAISED.load(Ordering::Relaxed), 0);

        // The real helpers: our own priority goes up and back; no window.
        raise_window(0);
        calm_window(0);
    }

    fn release(major: u32) -> wtm_core::update::Release {
        wtm_core::update::Release {
            version: (major, 0, 0),
            tag: format!("v{major}.0.0"),
            page: "https://example.invalid/r".into(),
            msi: Some((
                "https://example.invalid/a.msi".into(),
                "https://example.invalid/a.sha256".into(),
            )),
        }
    }

    /// Waits until the update state leaves `Checking` / `Installing`.
    fn settled(w: &Worker) -> UpdateState {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let s = w.data().update.clone();
            if !matches!(s, UpdateState::Checking | UpdateState::Installing(_)) {
                return s;
            }
            assert!(Instant::now() < deadline, "update never settled");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_check_never_disturbs_an_install_under_way() {
        let mut w = worker();
        w.updater.latest = || panic!("no check while installing");
        w.updater.download = |_, _| panic!("no second install");
        set_update(&w.data, UpdateState::Installing(release(99)));
        w.handle(UiCommand::CheckUpdate);
        w.handle(UiCommand::InstallUpdate(release(98)));
        assert_eq!(w.data().update, UpdateState::Installing(release(99)));

        // A check that was already running when the install began.
        finish_check(&w.data, UpdateState::Available(release(99)));
        assert_eq!(w.data().update, UpdateState::Installing(release(99)));
        set_update(&w.data, UpdateState::Checking);
        finish_check(&w.data, UpdateState::UpToDate);
        assert_eq!(w.data().update, UpdateState::UpToDate);
    }

    #[test]
    fn what_became_of_an_update_is_told_in_the_status_bar_and_in_events() {
        use wtm_core::update::Outcome;
        let _language = crate::i18n::scope(crate::i18n::Language::Turkish);
        for (outcome, level, english) in [
            (
                Outcome::Installed,
                EventLevel::Info,
                "The update to 0.36.0 was installed.",
            ),
            (
                Outcome::RestartNeeded,
                EventLevel::Info,
                "The update to 0.36.0 was installed; restart Windows to finish it.",
            ),
            (
                Outcome::Cancelled,
                EventLevel::Warn,
                "The update to 0.36.0 was canceled.",
            ),
            (
                Outcome::ChecksumChanged,
                EventLevel::Error,
                "The update to 0.36.0 was stopped: the installer changed after it was checked. \
                 Nothing was installed.",
            ),
            (
                Outcome::WrongPublisher,
                EventLevel::Error,
                "The update to 0.36.0 was stopped: the installer is not signed by this \
                 RustWTM's publisher. Nothing was installed; download it from the release page \
                 instead.",
            ),
            (
                Outcome::InstallerFailed(1603),
                EventLevel::Error,
                "The installer of 0.36.0 failed with code 1603.",
            ),
            (
                Outcome::NotStarted(2),
                EventLevel::Error,
                "The update to 0.36.0 could not start (Windows error 2).",
            ),
        ] {
            let mut d = Data::default();
            tell_update(&mut d, (0, 36, 0), outcome);
            assert_eq!(d.message, Some((level, english.to_owned())), "{outcome:?}");
            let event = d.events.back().unwrap();
            assert_eq!(
                (event.id, event.level, event.message.as_str()),
                (0, level, english)
            );
            // Kept in English, shown in the window's language.
            let shown = crate::i18n::message(english);
            assert_ne!(shown, english, "{english}");
            assert!(shown.contains("0.36.0"), "{shown}");
        }
    }

    #[test]
    fn checks_for_and_installs_updates_in_the_background() {
        let mut w = worker();
        w.updater.latest = || Ok(release(99));
        w.handle(UiCommand::CheckUpdate);
        assert_eq!(settled(&w), UpdateState::Available(release(99)));
        w.updater.latest = || Ok(release(0));
        w.handle(UiCommand::CheckUpdate);
        assert_eq!(settled(&w), UpdateState::UpToDate);
        w.updater.latest = || Err("offline".into());
        w.handle(UiCommand::CheckUpdate);
        assert_eq!(settled(&w), UpdateState::Failed("offline".into()));
        // A release already found stays offered when a later check fails:
        // the twice-daily recheck must not hide it for being offline.
        w.updater.latest = || Ok(release(99));
        w.handle(UiCommand::CheckUpdate);
        assert_eq!(settled(&w), UpdateState::Available(release(99)));
        w.updater.latest = || Err("offline".into());
        w.handle(UiCommand::CheckUpdate);
        assert_eq!(settled(&w), UpdateState::Available(release(99)));

        // A failed download is shown and nothing is installed.
        w.updater.download = |_, _| Err("checksum mismatch".into());
        w.updater.install = |_, _, _| panic!("must not install");
        w.handle(UiCommand::InstallUpdate(release(99)));
        assert_eq!(settled(&w), UpdateState::Failed("checksum mismatch".into()));

        // Success hands over to the installer and exits.
        let ctx = egui::Context::default();
        w.ctx = ctx.clone();
        w.updater.download = |_, dir| {
            Ok(wtm_core::update::Download {
                path: dir.join("a.msi"),
                sha256: [7; 32],
            })
        };
        w.updater.install = |msi, exe, version| {
            assert!(msi.path.ends_with("RustWTM-update\\a.msi"));
            assert_eq!(version, (99, 0, 0), "the outcome names the release");
            assert_eq!(msi.sha256, [7; 32]);
            assert_eq!(exe, std::env::current_exe().unwrap());
            Ok(())
        };
        w.handle(UiCommand::InstallUpdate(release(99)));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !crate::tray::exit_requested(&ctx) {
            assert!(Instant::now() < deadline, "did not exit for the installer");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(Updater::default().latest as usize != 0);
    }

    #[test]
    fn another_process_does_not_inherit_old_panel_results() {
        let mut w = worker();
        let target = |pid| ProcessRef {
            pid,
            create_time: 1,
            name: "x.exe".into(),
        };
        let report = || {
            Some(Ok(wtm_core::WaitReport {
                chains: Vec::new(),
                threads: 3,
                analyzed: 0,
                skipped: 0,
                complete: true,
                busy: false,
            }))
        };
        w.data().wait_report = Some((target(1), report()));
        // Read again for the same process (as after a command): kept.
        w.handle(UiCommand::Inspect(target(1)));
        assert!(w.data().wait_report.is_some());
        // Another process: gone, so going back reads it afresh.
        w.handle(UiCommand::Inspect(target(2)));
        assert!(w.data().wait_report.is_none());
    }

    #[test]
    fn firewall_rules_are_read_again_after_a_minute() {
        let mut w = worker();
        let marker = || Some(Ok(vec!["marker.exe".to_owned()]));
        // Read a moment ago: kept.
        w.firewall_at = Some(Instant::now());
        w.data().firewall = marker();
        w.handle(UiCommand::Load(Panel::Network));
        assert_eq!(w.data().firewall, marker());
        // A minute later, rules made elsewhere (or a failed read) are read
        // again.
        w.firewall_at = Instant::now().checked_sub(FIREWALL_REREAD);
        w.handle(UiCommand::Load(Panel::Network));
        assert_ne!(w.data().firewall, marker());
    }

    fn background_message(w: &Worker) -> (EventLevel, String) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(m) = w.data().message.take() {
                return m;
            }
            assert!(Instant::now() < deadline, "no message from the job");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn test_telegram(w: &mut Worker) {
        let session = w.data().service_session;
        w.handle(UiCommand::TestTelegram { session });
    }

    #[test]
    fn explorer_restarts_and_the_real_task_manager_report_their_outcome() {
        use wtm_sys::explorer::Restarted;
        let mut w = worker();
        w.handle(UiCommand::RestartExplorer);
        assert_eq!(
            background_message(&w),
            (EventLevel::Info, "Windows Explorer restarted".into())
        );
        w.restart_explorer = || Ok(Restarted::RestoredByWindows);
        w.handle(UiCommand::RestartExplorer);
        assert_eq!(
            background_message(&w),
            (
                EventLevel::Info,
                "Windows brought the desktop back by itself".into()
            )
        );
        w.restart_explorer = || Err("No Explorer is showing the desktop".into());
        w.handle(UiCommand::RestartExplorer);
        assert_eq!(background_message(&w).0, EventLevel::Error);

        w.native_task_manager = || Err("Cancelled at the administrator prompt".into());
        w.handle(UiCommand::OpenWindowsTaskManager);
        assert_eq!(
            background_message(&w),
            (
                EventLevel::Error,
                "Cannot open Windows Task Manager: Cancelled at the administrator prompt".into()
            )
        );
    }

    #[test]
    fn runs_tasks_and_restarts_elevated_in_the_background() {
        let mut w = worker();
        w.handle(UiCommand::Run {
            line: "notepad a.txt".into(),
            elevated: true,
        });
        assert_eq!(
            background_message(&w),
            (EventLevel::Info, "Started notepad a.txt".into())
        );
        w.launch = |_, _| Err("cancelled at the administrator prompt".into());
        w.handle(UiCommand::Run {
            line: "regedit".into(),
            elevated: true,
        });
        assert_eq!(
            background_message(&w).1,
            "Cannot run regedit: cancelled at the administrator prompt"
        );

        w.restart = || Err("no".into());
        w.handle(UiCommand::RestartElevated);
        assert_eq!(
            background_message(&w).1,
            "Cannot restart as administrator: no"
        );

        // Success closes the window.
        let ctx = egui::Context::default();
        ctx.run_pass(egui::RawInput::default(), |_| {})
            .textures_delta
            .clear();
        w.ctx = ctx.clone();
        w.restart = || Ok(());
        w.handle(UiCommand::RestartElevated);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let mut output = ctx.run_pass(egui::RawInput::default(), |_| {});
            output.textures_delta.clear();
            let commands = output
                .viewport_output
                .get(&egui::ViewportId::ROOT)
                .map(|v| v.commands.clone())
                .unwrap_or_default();
            if commands.contains(&egui::ViewportCommand::Close) {
                break;
            }
            assert!(Instant::now() < deadline, "window not closed");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(w.data().message.is_none());
    }

    #[test]
    fn local_mode_samples_loads_and_runs_commands() {
        let mut w = worker();
        w.tick();
        w.tick();
        {
            let d = w.data();
            assert_eq!(d.mode, Mode::Local);
            assert!(d.snapshot.is_some());
            assert_eq!(d.history.cpu.len(), 1, "first sample has no interval");
        }
        for panel in [
            Panel::Services,
            Panel::Users,
            Panel::Network,
            Panel::Startup,
            Panel::History,
        ] {
            w.handle(UiCommand::Load(panel));
        }
        {
            let d = w.data();
            assert!(matches!(d.services, Some(Ok(_))));
            assert!(matches!(d.sessions, Some(Ok(_))));
            assert!(matches!(d.connections, Some(Ok(_))));
            assert!(d.startup.is_some());
        }
        w.handle(UiCommand::LoadHistory { hours: 1 });
        let no_history = format!("{NO_SERVICE}, which is not running.");
        let no_config = format!("{NO_CONFIG}, which is not running.");
        assert!(matches!(&w.data().app_history, Some(Err(e)) if *e == no_history));
        w.handle(UiCommand::SaveConfig {
            toml: String::new(),
            base: None,
        });
        assert!(message(&w).1.ends_with(&no_config));
        test_telegram(&mut w);
        assert!(message(&w).1.contains(NO_TELEGRAM));
        w.handle(UiCommand::Load(Panel::Telegram));
        assert!(matches!(&w.data().telegram, Some(Err(e)) if e.starts_with(NO_TELEGRAM)));
        assert!(matches!(&w.data().config, Some(Err(e)) if *e == no_config));
        // Another version of the service is named as the reason.
        w.data().service_error = Some("service speaks protocol 6, client 7".into());
        w.handle(UiCommand::Load(Panel::Config));
        let text = match &w.data().config {
            Some(Err(e)) => e.clone(),
            other => panic!("{other:?}"),
        };
        assert!(
            text.starts_with(&format!(
                "{NO_CONFIG}, but the installed service is a different version (service speaks \
                 protocol 6, client 7). Update it with the installer of version"
            )),
            "{text}"
        );
        w.data().service_error = None;
        w.handle(UiCommand::LoadSeries {
            app: "x".into(),
            hours: 1,
        });
        // Said, not dropped: a dropped reply left the chart loading forever.
        assert!(matches!(&w.data().series, Some((_, 1, Err(e))) if e.starts_with(NO_SERVICE)));
        w.handle(UiCommand::LoadDeviceHistory {
            device: "disk:0".into(),
            hours: 24,
        });
        assert!(matches!(
            &w.data().device_history,
            Some(crate::device_history::Loaded { device, hours: 24, result: Err(e), .. })
                if device == "disk:0" && e.starts_with(NO_SERVICE)
        ));

        let child = spawn();
        w.tick();
        let t = target_of(&w, child.0.id());
        // Shown in the side panel, so its details follow every command.
        w.handle(UiCommand::Inspect(t.clone()));
        for command in [
            Command::Suspend,
            Command::Resume,
            Command::Priority(wtm_core::control::PriorityClass::BelowNormal),
            Command::Affinity(1),
            Command::AffinityTier(wtm_core::cpu::CoreSelection::All),
            Command::EcoQos(wtm_core::control::EcoQos::On),
            Command::Limit(Limits {
                cpu_percent: Some(50.0),
                memory_bytes: Some(1 << 30),
            }),
            Command::Unlimit,
            Command::TrimMemory,
        ] {
            w.handle(UiCommand::Control {
                target: t.clone(),
                command,
            });
            let (level, text) = message(&w);
            assert_eq!(level, EventLevel::Info, "{command:?}: {text}");
        }
        assert!(matches!(&w.data().details, Some((r, Ok(_))) if *r == t));
        w.handle(UiCommand::Control {
            target: t.clone(),
            command: Command::KillTree,
        });
        assert_eq!(message(&w).0, EventLevel::Info);
        assert!(
            w.data()
                .events
                .iter()
                .any(|e| e.message.starts_with("Local: End process tree"))
        );

        // A protected process is refused with a warning.
        let system = ProcessRef {
            pid: 4,
            create_time: 0,
            name: "System".into(),
        };
        w.handle(UiCommand::Control {
            target: system,
            command: Command::Kill,
        });
        assert_eq!(message(&w).0, EventLevel::Warn);

        // Service operations without rights or on unknown services warn.
        for op in [
            ServiceOp::Start,
            ServiceOp::Stop,
            ServiceOp::StartType(StartType::Manual),
        ] {
            w.handle(UiCommand::Service {
                name: "NoSuchServiceForRustWTMTests".into(),
                op,
            });
            assert_eq!(message(&w).0, EventLevel::Warn, "{op:?}");
        }
    }

    /// Answers every request with `respond` on `connections` connections
    /// (slow requests use one of their own), each until its client
    /// disconnects.
    fn serve(
        pipe: &str,
        connections: usize,
        respond: impl FnMut(Request) -> Response + Send + 'static,
    ) -> std::thread::JoinHandle<()> {
        let mut listener = wtm_sys::pipe::PipeListener::bind(pipe, wtm_ipc::PIPE_SDDL).unwrap();
        let respond = Arc::new(Mutex::new(respond));
        std::thread::spawn(move || {
            let served: Vec<_> = (0..connections)
                .map(|_| {
                    let mut conn = listener.accept().unwrap();
                    let respond = respond.clone();
                    std::thread::spawn(move || {
                        while let Ok(request) = read_frame::<Request>(&mut conn) {
                            let response = respond.lock().unwrap()(request);
                            let _ = write_frame(&mut conn, &response);
                        }
                    })
                })
                .collect();
            for s in served {
                s.join().unwrap();
            }
        })
    }

    fn hello() -> Response {
        Response::Hello {
            version: PROTOCOL_VERSION,
            admin: true,
        }
    }

    /// Connects to a server that hangs up right after the handshake.
    fn hang_up_after_hello(pipe: &str, admin: bool) -> Client {
        let mut listener = wtm_sys::pipe::PipeListener::bind(pipe, wtm_ipc::PIPE_SDDL).unwrap();
        let server = std::thread::spawn(move || {
            let mut conn = listener.accept().unwrap();
            let _ = read_frame::<Request>(&mut conn);
            let _ = write_frame(
                &mut conn,
                &Response::Hello {
                    version: PROTOCOL_VERSION,
                    admin,
                },
            );
        });
        let client = Client::connect_to(pipe).unwrap();
        server.join().unwrap();
        client
    }

    fn test_pipe(name: &str) -> String {
        format!(r"\\.\pipe\wtm-gui-test-{name}-{}", std::process::id())
    }

    /// Answers like the service would, until the client disconnects.
    fn fake_server(
        pipe: String,
        connections: usize,
        snapshot: Snapshot,
    ) -> std::thread::JoinHandle<()> {
        let target = ProcessRef {
            pid: 1,
            create_time: 1,
            name: "x.exe".into(),
        };
        serve(&pipe, connections, move |request| match request {
            Request::Hello { .. } => hello(),
            Request::Snapshot => Response::Snapshot(snapshot.clone()),
            Request::Status => Response::Status(Status::default()),
            Request::Events { .. } => Response::Events(vec![Event {
                id: 7,
                unix_ms: 0,
                level: EventLevel::Info,
                pid: None,
                name: None,
                message: "from service".into(),
                notify: true,
            }]),
            Request::Inspect(_) => Response::Error("denied".into()),
            Request::Control { .. } => Response::Control(vec![Outcome {
                target: target.clone(),
                result: Ok(()),
            }]),
            Request::History { .. } => Response::History {
                stats: Vec::new(),
                findings: Vec::new(),
            },
            Request::AppSeries { .. } => Response::Series(Vec::new()),
            Request::GetConfig => Response::Config {
                toml: "dry_run = true\n".into(),
                path: r"C:\cfg.toml".into(),
            },
            Request::SetConfig { .. } => Response::Done,
            Request::Recent => Response::Recent(
                (0..400)
                    .map(|i| wtm_ipc::SystemPoint {
                        at_ms: 1 + i * 1000,
                        cpu: i as f32 / 4.0,
                        memory: 50.0,
                        gpu: 1.0,
                        net_rx: 10.0,
                        net_tx: 20.0,
                        io_read: 30.0,
                        io_write: 40.0,
                        cores: vec![i as f32 / 4.0; 4],
                    })
                    .collect(),
            ),
            Request::GetTelegram => Response::Telegram(wtm_policy::TelegramConfig::default()),
            Request::SetTelegram(_) => Response::Done,
            Request::TestTelegram => Response::Text("sent".into()),
            Request::Hardware => Response::Hardware(wtm_core::hardware::HardwareReport::default()),
            Request::SetCooling { .. } => Response::Done,
            Request::CloseConnection { .. } => Response::Done,
            Request::Incidents { .. } => Response::Incidents(Default::default()),
            Request::StartupImpact => Response::StartupImpact(Vec::new()),
            Request::DeviceHistory { .. } => Response::DeviceHistory(None),
            Request::Firewall { .. } => Response::Done,
            Request::FirewallBlocked => Response::Blocked(Vec::new()),
            Request::DiskActivity => Response::DiskActivity {
                files: Vec::new(),
                seconds: 1.0,
            },
            Request::Foreground { .. } => Response::Done,
        })
    }

    #[test]
    fn a_limit_set_without_the_service_is_lifted_here_once_it_runs() {
        let child = spawn();
        let mut w = worker();
        w.tick();
        let t = target_of(&w, child.0.id());
        let limit = Limits {
            cpu_percent: Some(50.0),
            memory_bytes: Some(1 << 30),
        };
        w.handle(UiCommand::Control {
            target: t.clone(),
            command: Command::Limit(limit),
        });
        assert_eq!(message(&w).0, EventLevel::Info);
        assert!(w.limiter.is_limited(&t));
        // The service is now connected (any request would be refused).
        w.client = Some(hang_up_after_hello(&test_pipe("limit-lift"), true));
        w.handle(UiCommand::Control {
            target: t.clone(),
            command: Command::Unlimit,
        });
        assert_eq!(message(&w).0, EventLevel::Info, "lifted here, not sent");
        assert!(!w.limiter.is_limited(&t));
    }

    #[test]
    fn local_sampling_after_the_service_starts_afresh() {
        let mut w = worker();
        w.tick();
        w.tick();
        let interval = |w: &Worker| w.data().snapshot.as_ref().unwrap().interval;
        assert!(interval(&w).is_some());
        // The service measured for a while; then the connection was lost.
        w.sampler_paused = true;
        w.tick();
        assert!(
            interval(&w).is_none(),
            "no rates averaged over the service's time"
        );
        w.tick();
        assert!(interval(&w).is_some());
    }

    #[test]
    fn a_burst_of_controls_goes_through_one_connection_and_reports_failures() {
        let pipe = test_pipe("burst");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        // The main connection and the one for control requests: more would
        // be refused by a real service once 16 are open.
        let server = serve(&pipe, 2, move |request| match request {
            Request::Hello { .. } => hello(),
            Request::Control { target, .. } => {
                log.lock().unwrap().push(target.pid);
                let result = if target.pid == 13 {
                    Err("access denied".into())
                } else {
                    Ok(())
                };
                Response::Control(vec![Outcome { target, result }])
            }
            Request::Inspect(_) => Response::Error("denied".into()),
            other => panic!("{other:?}"),
        });
        let mut w = worker();
        w.pipe = pipe.clone();
        w.client = Some(Client::connect_to(&pipe).unwrap());
        // Something else is selected: its panel is left alone.
        let selected = ProcessRef {
            pid: 999,
            create_time: 1,
            name: "selected.exe".into(),
        };
        w.data().details = Some((selected.clone(), Err("kept".into())));
        for pid in 1..=40 {
            w.handle(UiCommand::Control {
                target: ProcessRef {
                    pid,
                    create_time: 1,
                    name: format!("node{pid}.exe"),
                },
                command: Command::Kill,
            });
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while seen.lock().unwrap().len() < 40 {
            assert!(Instant::now() < deadline, "{:?}", seen.lock().unwrap());
            std::thread::sleep(Duration::from_millis(10));
        }
        let (level, text) = background_message(&w);
        assert_eq!(level, EventLevel::Warn, "the failure is not hidden: {text}");
        assert!(text.contains("node13.exe"), "{text}");
        assert_eq!(*seen.lock().unwrap(), (1..=40).collect::<Vec<_>>());
        assert!(matches!(&w.data().details, Some((r, Err(e))) if *r == selected && e == "kept"));
        drop(w);
        server.join().unwrap();
    }

    #[test]
    fn service_mode_fetches_controls_and_falls_back_when_lost() {
        let pipe = test_pipe("service");
        let snapshot = Sampler::new().sample().unwrap();
        // The main connection, then one each for Control and TestTelegram.
        let server = fake_server(pipe.clone(), 3, snapshot);

        let mut w = worker();
        w.pipe = pipe.clone();
        w.client = Some(Client::connect_to(&pipe).unwrap());
        w.foreground = || Some((1, false));
        w.tick();
        {
            let d = w.data();
            assert_eq!(
                d.mode,
                Mode::Service {
                    admin: true,
                    verified: false
                }
            );
            assert!(d.status.is_some());
            assert_eq!(d.events.len(), 1);
            // The graphs start with the service's last minutes.
            assert_eq!(d.history.cpu.len(), HISTORY_LEN);
            assert_eq!(d.history.cpu.back(), Some(&(399.0 / 4.0)));
            assert_eq!(d.history.io_write.front(), Some(&40.0));
            assert_eq!(d.history.cores.len(), 4);
            assert_eq!(d.history.cores[0].len(), CORE_HISTORY_LEN);
        }
        assert_eq!(w.last_event, 7);

        let t = ProcessRef {
            pid: 1,
            create_time: 1,
            name: "x.exe".into(),
        };
        // The side panel shows it.
        w.data().details = Some((t.clone(), Err("loading".into())));
        w.handle(UiCommand::Control {
            target: t.clone(),
            command: Command::Suspend,
        });
        assert_eq!(background_message(&w).0, EventLevel::Info);
        // Inspect after the command went through the service and was refused.
        assert!(matches!(&w.data().details, Some((_, Err(e))) if e == "denied"));
        w.handle(UiCommand::LoadHistory { hours: 24 });
        assert!(matches!(w.data().app_history, Some(Ok(_))));
        w.handle(UiCommand::SaveConfig {
            toml: "dry_run = true\n".into(),
            base: None,
        });
        assert_eq!(message(&w).0, EventLevel::Info);
        assert!(
            matches!(&w.data().config, Some(Ok((path, toml))) if path == r"C:\cfg.toml" && toml.starts_with("dry_run"))
        );
        // An edit made from an older text (a second removal sent before the
        // first one's reload) would undo the first: it is refused.
        w.data().message = None;
        w.handle(UiCommand::save_config(
            "dry_run = false\n",
            "dry_run = false\n[[kill]]\nname = \"a.exe\"\n".into(),
        ));
        let (level, text) = message(&w);
        assert_eq!(level, EventLevel::Error);
        assert!(text.contains("changed since this page read it"), "{text}");
        // Made from what the service has: saved.
        w.handle(UiCommand::save_config(
            "dry_run = true\n",
            "dry_run = false\n".into(),
        ));
        assert_eq!(message(&w).0, EventLevel::Info);
        w.handle(UiCommand::LoadSeries {
            app: "x.exe".into(),
            hours: 24,
        });
        assert!(matches!(&w.data().series, Some((_, 24, Ok(_)))));
        let session = w.data().service_session;
        w.handle(UiCommand::SaveTelegram {
            config: wtm_policy::TelegramConfig::default(),
            session,
        });
        assert_eq!(message(&w).0, EventLevel::Info);
        assert!(matches!(w.data().telegram, Some(Ok(_))));
        test_telegram(&mut w);
        assert_eq!(
            background_message(&w),
            (EventLevel::Info, "sent".to_owned())
        );

        drop(w.client.take());
        server.join().unwrap();

        // A server that hangs up right after the handshake (as a restarting
        // service does): the next tick falls back to local sampling and
        // says that it reconnects.
        w.client = Some(hang_up_after_hello(&pipe, false));
        w.tick();
        assert_eq!(w.data().mode, Mode::Local);
        assert!(w.client.is_none());
        assert_eq!(message(&w), (EventLevel::Warn, RECONNECTING.to_owned()));
    }

    #[test]
    fn reconnect_scopes_cached_settings_and_saves_to_the_current_service() {
        let pipe = test_pipe("settings-disconnected");
        let server = serve(&pipe, 1, |request| match request {
            Request::Hello { .. } => hello(),
            Request::Snapshot => Response::Error("waiting for fixture sample".into()),
            Request::Status => Response::Status(Status::default()),
            Request::Events { .. } => Response::Events(Vec::new()),
            Request::Recent => Response::Recent(Vec::new()),
            Request::GetConfig => Response::Config {
                toml: "[[kill]]\nname = \"fixture.exe\"\n".into(),
                path: "fixture.toml".into(),
            },
            Request::GetTelegram => Response::Telegram(wtm_policy::TelegramConfig::default()),
            other => panic!("unexpected fixture request: {other:?}"),
        });
        let mut w = worker();
        w.pipe = pipe.clone();
        w.next_connect = Instant::now();
        w.tick();
        w.handle(UiCommand::Load(Panel::Config));
        w.handle(UiCommand::Load(Panel::Telegram));
        let old_session = {
            let d = w.data();
            assert!(matches!(d.mode, Mode::Service { .. }));
            assert!(matches!(d.config, Some(Ok(_))));
            assert_eq!(d.kill_list.len(), 1);
            assert!(matches!(d.telegram, Some(Ok(_))));
            d.service_session
        };
        drop(w.client.take());
        server.join().unwrap();

        w.client = Some(hang_up_after_hello(&pipe, true));
        w.tick();
        {
            let d = w.data();
            assert_eq!(d.mode, Mode::Local);
            assert!(
                d.config.is_none() && d.kill_list.is_empty() && d.telegram.is_none(),
                "old configuration retained={}, kill entries={}, Telegram settings retained={}",
                d.config.is_some(),
                d.kill_list.len(),
                d.telegram.is_some(),
            );
        }

        let saves = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let received = saves.clone();
        let replacement = serve(&pipe, 1, move |request| match request {
            Request::Hello { .. } => hello(),
            Request::Snapshot => Response::Error("waiting for fixture sample".into()),
            Request::Status => Response::Status(Status::default()),
            Request::Events { .. } => Response::Events(Vec::new()),
            Request::Recent => Response::Recent(Vec::new()),
            Request::GetConfig => Response::Config {
                toml: "dry_run = true\n".into(),
                path: "replacement.toml".into(),
            },
            Request::GetTelegram => Response::Telegram(wtm_policy::TelegramConfig::default()),
            Request::SetTelegram(_) => {
                received.fetch_add(1, Ordering::Relaxed);
                Response::Done
            }
            other => panic!("unexpected fixture request: {other:?}"),
        });
        w.next_connect = Instant::now();
        w.tick();
        let current_session = {
            let d = w.data();
            assert!(matches!(d.mode, Mode::Service { .. }));
            assert!(matches!(&d.config, Some(Ok((path, _))) if path == "replacement.toml"));
            assert!(d.kill_list.is_empty());
            assert!(d.telegram.is_none());
            assert_ne!(d.service_session, old_session);
            d.service_session
        };
        w.handle(UiCommand::SaveTelegram {
            config: Default::default(),
            session: old_session,
        });
        assert_eq!(saves.load(Ordering::Relaxed), 0);
        assert!(message(&w).1.contains("configuration changed"));
        w.handle(UiCommand::SaveTelegram {
            config: Default::default(),
            session: current_session,
        });
        assert_eq!(saves.load(Ordering::Relaxed), 1);
        assert_eq!(message(&w).0, EventLevel::Info);
        drop(w.client.take());
        replacement.join().unwrap();
    }

    #[test]
    fn disconnect_drops_recorded_history_caches() {
        let pipe = test_pipe("history-disconnected");
        let server = serve(&pipe, 1, |request| match request {
            Request::Hello { .. } => hello(),
            Request::Snapshot => Response::Error("waiting for fixture sample".into()),
            Request::Status => Response::Status(Status::default()),
            Request::Events { .. } => Response::Events(Vec::new()),
            Request::Recent => Response::Recent(Vec::new()),
            Request::History { .. } => Response::History {
                stats: Vec::new(),
                findings: Vec::new(),
            },
            Request::AppSeries { .. } => Response::Series(Vec::new()),
            Request::DeviceHistory { .. } => Response::DeviceHistory(None),
            other => panic!("unexpected fixture request: {other:?}"),
        });
        let mut w = worker();
        w.pipe = pipe.clone();
        w.next_connect = Instant::now();
        w.tick();
        w.handle(UiCommand::LoadHistory { hours: 24 });
        w.handle(UiCommand::LoadSeries {
            app: "fixture.exe".into(),
            hours: 24,
        });
        w.handle(UiCommand::LoadDeviceHistory {
            device: "disk:1".into(),
            hours: 24,
        });
        {
            let d = w.data();
            assert!(matches!(d.app_history, Some(Ok(_))));
            assert!(matches!(d.series, Some((_, _, Ok(_)))));
            assert!(matches!(
                d.device_history,
                Some(crate::device_history::Loaded { result: Ok(_), .. })
            ));
        }
        drop(w.client.take());
        server.join().unwrap();
        w.client = Some(hang_up_after_hello(&pipe, true));
        w.tick();
        let d = w.data();
        assert_eq!(d.mode, Mode::Local);
        assert!(
            d.app_history.is_none() && d.series.is_none() && d.device_history.is_none(),
            "old summary retained={}, app series retained={}, device history retained={}",
            d.app_history.is_some(),
            d.series.is_some(),
            d.device_history.is_some(),
        );
    }

    static NOTIFIED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    fn count_notification(_: &Event) {
        NOTIFIED.fetch_add(1, Ordering::Relaxed);
    }

    fn x_exe() -> ProcessRef {
        ProcessRef {
            pid: 1,
            create_time: 1,
            name: "x.exe".into(),
        }
    }

    #[test]
    fn an_empty_initial_backlog_does_not_silence_the_first_new_event() {
        static NOTICES: AtomicIsize = AtomicIsize::new(0);
        NOTICES.store(0, Ordering::Relaxed);
        let recent_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let calls = recent_calls.clone();
        let pipe = test_pipe("empty-backlog");
        let mut fetched = 0;
        let server = serve(&pipe, 2, move |request| match request {
            Request::Hello { .. } => hello(),
            Request::Snapshot => Response::Error("no sample yet".into()),
            Request::Status => Response::Status(Status::default()),
            Request::Recent => {
                calls.fetch_add(1, Ordering::Relaxed);
                Response::Recent(Vec::new())
            }
            Request::Events { .. } => {
                fetched += 1;
                Response::Events(match fetched {
                    1 | 3 => Vec::new(),
                    n => {
                        let mut e = event(n - 1, n);
                        e.notify = n == 2 || n >= 5;
                        vec![e]
                    }
                })
            }
            _ => Response::Done,
        });
        let mut w = worker();
        w.pipe = pipe;
        w.next_connect = Instant::now();
        w.notifications.store(true, Ordering::Relaxed);
        w.notify = |_| {
            NOTICES.fetch_add(1, Ordering::Relaxed);
        };
        w.tick();
        assert_eq!(
            NOTICES.load(Ordering::Relaxed),
            0,
            "control: empty backlog is silent"
        );
        w.tick();
        println!(
            "EXPECTED: 1 notification for first new event; ACTUAL: {}",
            NOTICES.load(Ordering::Relaxed)
        );
        assert_eq!(NOTICES.load(Ordering::Relaxed), 1);
        w.tick();
        w.tick();
        assert_eq!(
            NOTICES.load(Ordering::Relaxed),
            1,
            "empty polls and non-notifying events stay silent"
        );
        assert_eq!(
            recent_calls.load(Ordering::Relaxed),
            1,
            "history backfill happens once per connection"
        );
        assert_eq!(ids(&w.data().events), [1, 3]);
        // Reconnecting starts a new backlog, without replaying its notices.
        w.client = None;
        w.next_connect = Instant::now();
        w.tick();
        assert_eq!(
            NOTICES.load(Ordering::Relaxed),
            1,
            "reconnected backlog stays silent"
        );
        w.tick();
        assert_eq!(
            NOTICES.load(Ordering::Relaxed),
            2,
            "new events after reconnect are announced"
        );
        assert_eq!(recent_calls.load(Ordering::Relaxed), 2);
        assert_eq!(ids(&w.data().events), [4, 5]);
        drop(w);
        server.join().unwrap();
    }

    #[test]
    fn connects_notifies_and_handles_odd_answers() {
        let pipe = test_pipe("odd");
        let mut next_event = 0;
        let server = serve(&pipe, 3, move |request| match request {
            Request::Hello { .. } => hello(),
            // The service has not sampled yet.
            Request::Snapshot => Response::Error("no sample yet".into()),
            Request::Status => Response::Status(Status::default()),
            Request::Events { .. } => {
                next_event += 1;
                Response::Events(vec![Event {
                    id: next_event,
                    unix_ms: 0,
                    level: EventLevel::Warn,
                    pid: Some(1),
                    name: Some("x.exe".into()),
                    message: "limited".into(),
                    notify: true,
                }])
            }
            Request::Inspect(_) => Response::Details(ProcessDetails {
                path: None,
                command_line: None,
                user: None,
                priority: None,
                affinity: None,
                eco_qos: None,
                io_priority: None,
                memory_priority: None,
                critical: None,
                protected: None,
            }),
            Request::Control { .. } => Response::Error("refused".into()),
            Request::History { .. } => Response::Series(Vec::new()),
            Request::AppSeries { .. } => Response::Error("unknown app".into()),
            Request::GetConfig => Response::Done,
            Request::SetConfig { .. } => Response::Error("invalid configuration: x".into()),
            Request::Recent | Request::GetTelegram | Request::SetTelegram(_) => Response::Done,
            Request::TestTelegram => Response::Error("chat 1: chat not found".into()),
            Request::Hardware => Response::Hardware(wtm_core::hardware::HardwareReport::default()),
            Request::SetCooling { .. } => Response::Done,
            Request::CloseConnection { .. } => Response::Done,
            Request::Incidents { .. } => Response::Incidents(Default::default()),
            Request::StartupImpact => Response::StartupImpact(Vec::new()),
            Request::DeviceHistory { .. } => Response::DeviceHistory(None),
            Request::Firewall { .. } => Response::Done,
            Request::FirewallBlocked => Response::Blocked(Vec::new()),
            Request::DiskActivity => Response::DiskActivity {
                files: Vec::new(),
                seconds: 1.0,
            },
            Request::Foreground { .. } => Response::Error("not a process of your session".into()),
        });

        let mut w = worker();
        w.pipe = pipe;
        w.next_connect = Instant::now();
        w.notify = count_notification;
        w.foreground = || Some((1, false));
        w.notifications.store(true, Ordering::Relaxed);
        w.tick();
        assert!(w.client.is_some(), "tick connects to the pipe");
        assert!(w.data().snapshot.is_none());
        assert_eq!(
            w.data().sample_freshness(Instant::now()),
            SampleFreshness::Stale(None)
        );
        // The backlog fetched right after connecting is not announced.
        assert_eq!(NOTIFIED.load(Ordering::Relaxed), 0);
        w.tick();
        assert_eq!(NOTIFIED.load(Ordering::Relaxed), 1);
        assert_eq!(w.last_event, 2);

        w.data().details = Some((x_exe(), Err("loading".into())));
        w.handle(UiCommand::Control {
            target: x_exe(),
            command: Command::Resume,
        });
        let (level, text) = background_message(&w);
        assert_eq!(level, EventLevel::Warn);
        assert!(text.ends_with("refused"), "{text}");
        assert!(matches!(&w.data().details, Some((_, Ok(_)))));
        w.handle(UiCommand::LoadHistory { hours: 1 });
        assert!(
            matches!(&w.data().app_history, Some(Err(e)) if e.starts_with("unexpected response"))
        );
        w.handle(UiCommand::LoadSeries {
            app: "x.exe".into(),
            hours: 1,
        });
        assert!(matches!(&w.data().series, Some((_, 1, Err(e))) if e == "unknown app"));
        w.handle(UiCommand::SaveConfig {
            toml: String::new(),
            base: None,
        });
        let (level, text) = message(&w);
        assert_eq!(level, EventLevel::Error);
        assert!(text.ends_with("invalid configuration: x"), "{text}");
        assert!(matches!(&w.data().config, Some(Err(e)) if e.starts_with("unexpected response")));
        test_telegram(&mut w);
        assert!(background_message(&w).1.ends_with("chat not found"));
        w.handle(UiCommand::Load(Panel::Telegram));
        assert!(matches!(&w.data().telegram, Some(Err(e)) if e.starts_with("unexpected response")));

        drop(w.client.take());
        server.join().unwrap();
    }

    #[test]
    fn requests_on_a_dead_connection_fail_cleanly() {
        let mut w = worker();
        w.pipe = test_pipe("dead");
        w.client = Some(hang_up_after_hello(&w.pipe, true));
        w.handle(UiCommand::LoadHistory { hours: 1 });
        assert!(matches!(w.data().app_history, Some(Err(_))));
        w.handle(UiCommand::SaveConfig {
            toml: String::new(),
            base: None,
        });
        assert_eq!(message(&w).0, EventLevel::Error);
        assert!(matches!(w.data().config, Some(Err(_))));
        // The connection for the request cannot be made either.
        w.data().details = Some((x_exe(), Err("loading".into())));
        w.handle(UiCommand::Control {
            target: x_exe(),
            command: Command::Kill,
        });
        assert_eq!(background_message(&w).0, EventLevel::Warn);
        assert!(matches!(&w.data().details, Some((_, Err(_)))));
    }

    fn event(id: u64, unix_ms: u64) -> Event {
        Event {
            id,
            unix_ms,
            level: EventLevel::Info,
            pid: None,
            name: None,
            message: format!("event {id}"),
            notify: false,
        }
    }

    fn ids(events: &VecDeque<Event>) -> Vec<u64> {
        events.iter().map(|e| e.id).collect()
    }

    #[test]
    fn reconnecting_does_not_repeat_service_events() {
        let mut events = VecDeque::new();
        merge_events(&mut events, vec![event(1, 10), event(2, 20)], true);
        merge_events(&mut events, vec![event(3, 30)], false);
        // A local action between the service's events.
        events.push_back(event(0, 35));
        // Events already shown are not added twice.
        merge_events(&mut events, vec![event(3, 30), event(4, 40)], false);
        assert_eq!(ids(&events), [1, 2, 3, 0, 4]);
        // After reconnecting the backlog replaces the service events and the
        // local one keeps its place in time.
        merge_events(
            &mut events,
            (1..=5).map(|i| event(i, i * 10)).collect(),
            true,
        );
        assert_eq!(ids(&events), [1, 2, 3, 0, 4, 5]);
        // A restarted service may count from 1 again.
        merge_events(&mut events, vec![event(1, 100)], true);
        assert_eq!(ids(&events), [0, 1]);
        // Never more than are kept.
        merge_events(
            &mut events,
            (1..=EVENTS_KEPT as u64 + 10)
                .map(|i| event(i, 100 + i))
                .collect(),
            true,
        );
        assert_eq!(events.len(), EVENTS_KEPT);
        assert_eq!(events.back().map(|e| e.id), Some(EVENTS_KEPT as u64 + 10));
    }

    #[test]
    fn the_service_problem_is_read_from_the_connection_error() {
        use ServiceProblem::*;
        assert_eq!(service_problem(None), NotRunning);
        assert_eq!(
            service_problem(Some(
                "The system cannot find the file specified. (os error 2)"
            )),
            NotRunning
        );
        assert_eq!(
            service_problem(Some("service speaks protocol 12, client 13")),
            Older
        );
        assert_eq!(
            service_problem(Some("service speaks protocol 14, client 13")),
            Newer
        );
        assert_eq!(
            service_problem(Some("unexpected handshake reply: Done")),
            Older
        );
        assert_eq!(
            service_problem(Some("the pipe is not served by the RustWTM service")),
            Impostor
        );
        let data = Mutex::new(Data {
            service_error: Some("service speaks protocol 14, client 13".into()),
            ..Data::default()
        });
        let text = without_service(&data, NO_CONFIG);
        assert!(text.contains("newer than this window"), "{text}");
        assert!(text.contains("Restart RustWTM"), "{text}");
        data.lock().unwrap().service_error =
            Some("the pipe is not served by the RustWTM service".into());
        assert!(without_service(&data, NO_CONFIG).contains("another program"));
    }

    #[test]
    fn errors_are_worded_for_the_window() {
        let denied = "access denied to process 42 (try an elevated prompt)";
        assert_eq!(
            gui_error(denied, false),
            "access denied to process 42 (restart RustWTM as administrator)"
        );
        assert_eq!(
            gui_error(denied, true),
            "access denied to process 42 (Windows protects it even from administrators)"
        );
        assert_eq!(
            gui_error("process 42 no longer exists", false),
            "process 42 no longer exists"
        );
        let mut data = Data::default();
        report(
            &mut data,
            Command::Kill,
            vec![failed(&x_exe(), denied.into())],
            true,
        );
        let text = data.message.unwrap().1;
        assert!(
            text.ends_with("(restart RustWTM as administrator)"),
            "{text}"
        );
        assert!(data.events[0].message.ends_with("as administrator)"));

        let broken = io::Error::from_raw_os_error(109);
        assert_eq!(lost_connection(&broken), RECONNECTING);
        let eof = io::Error::from(io::ErrorKind::UnexpectedEof);
        assert_eq!(lost_connection(&eof), RECONNECTING);
        let odd = io::Error::other("unexpected response: Done");
        assert_eq!(
            lost_connection(&odd),
            "Lost connection to service: unexpected response: Done"
        );
    }

    #[test]
    fn slow_requests_do_not_hold_up_the_worker() {
        let pipe = test_pipe("slow");
        let snapshot = Sampler::new().sample().unwrap();
        let (started, entered) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let wait = Duration::from_secs(10);
        // The Telegram reply stays blocked until the command handler returns.
        let server = serve(&pipe, 2, move |request| match request {
            Request::Hello { .. } => hello(),
            Request::Snapshot => Response::Snapshot(snapshot.clone()),
            Request::Status => Response::Status(Status::default()),
            Request::Events { .. } => Response::Events(Vec::new()),
            Request::TestTelegram => {
                started.send(()).unwrap();
                resume.recv_timeout(wait).unwrap();
                Response::Text("sent".into())
            }
            _ => Response::Done,
        });
        let mut w = worker();
        w.pipe = pipe.clone();
        w.next_connect = Instant::now();
        w.tick();
        test_telegram(&mut w);
        entered.recv_timeout(wait).unwrap();
        release.send(()).unwrap();
        assert_eq!(background_message(&w).1, "sent");
        drop(w.client.take());
        server.join().unwrap();
    }

    fn telegram_test_service_reply(request: Request) -> Response {
        match request {
            Request::Hello { .. } => hello(),
            Request::Snapshot => Response::Error("waiting for fixture sample".into()),
            Request::Status => Response::Status(Status::default()),
            Request::Events { .. } => Response::Events(Vec::new()),
            Request::Recent => Response::Recent(Vec::new()),
            Request::GetConfig => Response::Config {
                toml: "dry_run = true\n".into(),
                path: "fixture.toml".into(),
            },
            other => panic!("unexpected fixture request: {other:?}"),
        }
    }

    #[test]
    fn a_late_telegram_reply_preserves_the_connection_message() {
        let wait = Duration::from_secs(10);
        let mut failures = Vec::new();
        for reconnect in [false, true] {
            let pipe = test_pipe(&format!("late-telegram-{reconnect}"));
            let (started, entered) = mpsc::channel();
            let (release, resume) = mpsc::channel();
            let server = serve(&pipe, 2, move |request| match request {
                Request::TestTelegram => {
                    started.send(()).unwrap();
                    resume.recv_timeout(wait).unwrap();
                    Response::Text("old test result".into())
                }
                other => telegram_test_service_reply(other),
            });
            let mut w = worker();
            w.pipe = pipe;
            w.next_connect = Instant::now();
            w.tick();
            let original = w.data().service_session;
            test_telegram(&mut w);
            entered.recv_timeout(wait).unwrap();

            drop(w.client.take());
            let closed = test_pipe(&format!("closed-telegram-{reconnect}"));
            w.client = Some(hang_up_after_hello(&closed, true));
            w.tick();
            assert_eq!(w.data().mode, Mode::Local);
            let replacement = reconnect.then(|| {
                w.pipe = test_pipe("replacement-telegram");
                let server = serve(&w.pipe, 1, telegram_test_service_reply);
                w.next_connect = Instant::now();
                w.tick();
                assert!(matches!(w.data().mode, Mode::Service { .. }));
                assert_ne!(w.data().service_session, original);
                server
            });
            let expected = (EventLevel::Warn, "current connection message".to_owned());
            w.data().message = Some(expected.clone());
            let (repaint, finished) = mpsc::channel();
            w.ctx.set_repaint_observer(move |_| {
                let _ = repaint.send(());
            });
            release.send(()).unwrap();
            finished.recv_timeout(wait).unwrap();
            let actual = message(&w);
            if actual != expected {
                failures.push(format!("reconnect={reconnect}: {actual:?}"));
            }

            drop(w.client.take());
            server.join().unwrap();
            if let Some(server) = replacement {
                server.join().unwrap();
            }
        }
        assert!(
            failures.is_empty(),
            "expected the current connection message, got {failures:?}"
        );
    }

    #[test]
    fn an_old_telegram_test_command_is_not_sent_to_a_replacement_service() {
        let mut w = worker();
        w.pipe = test_pipe("queued-telegram-old");
        let original = serve(&w.pipe, 1, telegram_test_service_reply);
        w.next_connect = Instant::now();
        w.tick();
        let original_session = w.data().service_session;
        let old_click = UiCommand::TestTelegram {
            session: original_session,
        };
        drop(w.client.take());
        original.join().unwrap();

        let closed = test_pipe("queued-telegram-closed");
        w.client = Some(hang_up_after_hello(&closed, true));
        w.tick();
        assert_eq!(w.data().mode, Mode::Local);
        w.pipe = test_pipe("queued-telegram-new");
        let sends = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = sends.clone();
        let replacement = serve(&w.pipe, 2, move |request| match request {
            Request::TestTelegram => {
                seen.fetch_add(1, Ordering::Relaxed);
                Response::Text("replacement handled the test".into())
            }
            other => telegram_test_service_reply(other),
        });
        w.next_connect = Instant::now();
        w.tick();
        assert!(matches!(w.data().mode, Mode::Service { .. }));
        assert_ne!(w.data().service_session, original_session);
        w.data().message = None;
        w.handle(old_click);
        let denial = background_message(&w);
        let stale_sends = sends.load(Ordering::Relaxed);
        if stale_sends == 0 {
            test_telegram(&mut w);
            assert_eq!(
                background_message(&w),
                (EventLevel::Info, "replacement handled the test".into())
            );
            assert_eq!(sends.load(Ordering::Relaxed), 1);
        }
        drop(w.client.take());
        replacement.join().unwrap();
        assert_eq!(
            stale_sends, 0,
            "the old click reached the replacement service: {denial:?}"
        );
        assert_eq!(denial.0, EventLevel::Error);
        assert!(
            denial.1.contains("service connection changed"),
            "{denial:?}"
        );
    }

    #[test]
    fn fetch_rejects_unexpected_answers() {
        for stage in 0..3 {
            let pipe = test_pipe(&format!("fetch{stage}"));
            let server = serve(&pipe, 1, move |request| match (request, stage) {
                (Request::Hello { .. }, _) => hello(),
                (Request::Snapshot, 0) | (Request::Status, 1) | (Request::Events { .. }, 2) => {
                    Response::Series(Vec::new())
                }
                (Request::Snapshot, _) => Response::Error("no sample yet".into()),
                _ => Response::Status(Status::default()),
            });
            let mut w = worker();
            w.client = Some(Client::connect_to(&pipe).unwrap());
            w.tick();
            assert!(w.client.is_none(), "stage {stage}");
            let (_, text) = message(&w);
            assert!(
                text.starts_with("Lost connection to service: unexpected response"),
                "{text}"
            );
            server.join().unwrap();
        }
    }

    #[test]
    fn startup_and_service_messages() {
        let denied = io::Error::from(io::ErrorKind::PermissionDenied);
        let missing = io::Error::from(io::ErrorKind::NotFound);
        assert_eq!(
            startup_message("App", true, Ok(())),
            (EventLevel::Info, "Enabled startup entry App".into())
        );
        assert_eq!(
            startup_message("App", false, Ok(())).1,
            "Disabled startup entry App"
        );
        assert!(
            startup_message("App", false, Err(denied))
                .1
                .contains("access denied")
        );
        assert_eq!(
            startup_message("App", false, Err(missing)).0,
            EventLevel::Warn
        );

        let nt = |status| wtm_core::Error::Nt { call: "x", status };
        assert_eq!(
            service_message(ServiceOp::Stop, "Fax", Ok(())),
            (EventLevel::Info, "Stop: Fax".into())
        );
        let (level, text) = service_message(ServiceOp::Start, "Fax", Err(nt(0xC000_0022)));
        assert_eq!(level, EventLevel::Warn);
        assert!(text.contains("access denied"), "{text}");
        let (_, text) = service_message(ServiceOp::Start, "Fax", Err(nt(0xC000_0001)));
        assert!(text.starts_with("Start Fax failed"), "{text}");
    }

    #[test]
    fn toggling_a_startup_entry_reports_and_reloads() {
        use winreg::RegKey;
        use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE};
        const APPROVED_RUN: &str =
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
        // The approval flag is written even without a matching Run value;
        // remove it again whatever happens.
        struct Cleanup(String);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                if let Ok(key) = RegKey::predef(HKEY_CURRENT_USER)
                    .open_subkey_with_flags(APPROVED_RUN, KEY_SET_VALUE)
                {
                    let _ = key.delete_value(&self.0);
                }
            }
        }
        let name = format!("RustWTM-gui-test-{}", std::process::id());
        let _cleanup = Cleanup(name.clone());
        let mut w = worker();
        w.handle(UiCommand::SetStartup {
            entry: StartupEntry {
                name: name.clone(),
                command: "notepad.exe".into(),
                scope: wtm_core::startup::StartupScope::CurrentUser,
                source: wtm_core::startup::StartupSource::Run,
                enabled: true,
            },
            enabled: false,
        });
        assert_eq!(
            message(&w),
            (EventLevel::Info, format!("Disabled startup entry {name}"))
        );
        assert!(w.data().startup.is_some());
    }

    #[test]
    fn sampling_failure_keeps_the_last_sample_and_recovers_on_success() {
        let mut d = Data::default();
        publish_local(&mut d, Ok(crate::ui_tests::snapshot()));
        let received = d.sample_received_at;
        assert!(received.is_some());
        let snapshot = d.snapshot.clone().unwrap();
        let history = d.history.cpu.clone();
        let action_message = Some((EventLevel::Info, "Independent action result".into()));
        d.message = action_message.clone();
        d.mode = Mode::Service {
            admin: true,
            verified: true,
        };
        publish_local(
            &mut d,
            Err(wtm_core::Error::Nt {
                call: "sample",
                status: 1,
            }),
        );
        assert_eq!(d.mode, Mode::Local);
        assert!(d.sample_error.is_some());
        assert_eq!(d.sample_received_at, received);
        assert!(Arc::ptr_eq(d.snapshot.as_ref().unwrap(), &snapshot));
        assert_eq!(d.history.cpu, history);
        assert_eq!(d.message, action_message);
        assert!(matches!(
            d.sample_freshness(received.unwrap()),
            SampleFreshness::Stale(Some(_))
        ));
        publish_local(&mut d, Ok(crate::ui_tests::snapshot()));
        assert!(d.sample_error.is_none());
        assert_eq!(d.message, action_message);
        assert!(matches!(
            d.sample_freshness(d.sample_received_at.unwrap()),
            SampleFreshness::Current(_)
        ));
    }

    #[test]
    fn freshness_uses_elapsed_time_and_allows_slow_sampling() {
        let now = Instant::now();
        let mut d = Data::default();
        assert_eq!(d.sample_freshness(now), SampleFreshness::Waiting);
        d.sample_error = Some("unavailable".into());
        assert_eq!(d.sample_freshness(now), SampleFreshness::Stale(None));
        d.sample_error = None;
        d.sample_received_at = Some(now);
        d.snapshot = Some(Arc::new(crate::ui_tests::snapshot()));
        assert_eq!(
            d.sample_freshness(now + Duration::from_millis(4999)),
            SampleFreshness::Current(Duration::from_millis(4999))
        );
        assert_eq!(
            d.sample_freshness(now + Duration::from_secs(5)),
            SampleFreshness::Stale(Some(Duration::from_secs(5)))
        );
        Arc::make_mut(d.snapshot.as_mut().unwrap()).interval = Some(Duration::from_secs(10));
        assert_eq!(
            d.sample_freshness(now + Duration::from_secs(29)),
            SampleFreshness::Current(Duration::from_secs(29))
        );
        assert_eq!(
            d.sample_freshness(now + Duration::from_secs(30)),
            SampleFreshness::Stale(Some(Duration::from_secs(30)))
        );
    }

    #[test]
    fn local_samples_history_and_notifications() {
        let mut d = Data::default();
        publish_local(
            &mut d,
            Err(wtm_core::Error::Nt {
                call: "x",
                status: 1,
            }),
        );
        assert!(d.sample_error.as_ref().unwrap().contains('x'));

        let mut s = crate::ui_tests::snapshot();
        s.system.memory_total = 0;
        publish_local(&mut d, Ok(s));
        assert_eq!(d.mode, Mode::Local);
        assert_eq!(d.history.memory, [0.0]);
        // One small history per logical processor of the sample.
        assert_eq!(d.history.cores.len(), 4);
        assert_eq!(d.history.cores[0], [95.0]);

        let mut q: VecDeque<u32> = (0..5).collect();
        trim(&mut q, 3);
        assert_eq!(q, [2, 3, 4]);

        assert_eq!(unexpected(Response::Error("e".into())).to_string(), "e");
        let mut e = Event {
            id: 1,
            unix_ms: 0,
            level: EventLevel::Info,
            pid: Some(5),
            name: Some("x.exe".into()),
            message: "body".into(),
            notify: true,
        };
        let n = notification(&e);
        assert_eq!(
            (n.summary.as_str(), n.body.as_str()),
            ("RustWTM: x.exe (5)", "body")
        );
        e.pid = None;
        assert_eq!(notification(&e).summary, "RustWTM");
    }

    static OPENED: Mutex<Vec<String>> = Mutex::new(Vec::new());

    #[test]
    fn open_location_shows_the_image_or_reports_why_not() {
        let mut w = worker();
        w.open = |path| {
            OPENED.lock().unwrap().push(path.to_owned());
            Ok(())
        };
        let me = ProcessRef {
            pid: std::process::id(),
            create_time: wtm_sys::control::ProcessHandle::open(
                std::process::id(),
                wtm_sys::control::Access::QUERY,
            )
            .unwrap()
            .create_time()
            .unwrap(),
            name: "me.exe".into(),
        };
        w.handle(UiCommand::OpenLocation(me.clone()));
        let exe = std::env::current_exe().unwrap();
        assert_eq!(
            OPENED.lock().unwrap().as_slice(),
            [exe.display().to_string()]
        );
        assert!(w.data().message.is_none());

        w.open = |_| Err(io::Error::other("no explorer"));
        w.handle(UiCommand::OpenLocation(me));
        assert!(message(&w).1.ends_with("no explorer"));

        w.handle(UiCommand::OpenLocation(ProcessRef {
            pid: 0xFFFF_FFF0,
            create_time: 1,
            name: "gone.exe".into(),
        }));
        let (level, text) = message(&w);
        assert_eq!(level, EventLevel::Error);
        assert!(
            text.starts_with("Cannot open the location of gone.exe"),
            "{text}"
        );
    }

    #[test]
    fn blocked_notification_names_the_program() {
        let n = blocked_notification("xmrig.exe");
        assert_eq!(n.summary, "Program blocked");
        assert_eq!(n.body, "RustWTM prevented xmrig.exe from starting.");
    }

    #[test]
    fn notifications_follow_language_and_preserve_program_names() {
        use crate::i18n::{Language, scope};
        for (language, title) in [
            (Language::Turkish, "Program engellendi"),
            (Language::German, "Programm blockiert"),
            (Language::French, "Programme bloqué"),
            (Language::Spanish, "Programa bloqueado"),
        ] {
            let _language = scope(language);
            let n = blocked_notification("çğİıöşü-{0}.exe");
            assert_eq!(n.summary, title);
            assert!(n.body.contains("çğİıöşü-{0}.exe"));
            let event = Event {
                id: 1,
                unix_ms: 0,
                level: EventLevel::Info,
                pid: Some(5),
                name: Some("çğİıöşü.exe".into()),
                message: "blocked from starting: çğİıöşü.exe".into(),
                notify: true,
            };
            let n = notification(&event);
            assert!(n.summary.contains("çğİıöşü.exe (5)"));
            assert_ne!(n.body, event.message);
            assert!(n.body.contains("çğİıöşü.exe"));
        }
    }

    #[test]
    fn kernel_share_per_processor_excludes_idle_and_needs_matching_samples() {
        use wtm_sys::system::CpuTimes;
        let t = |idle, kernel, user| CpuTimes {
            idle,
            kernel,
            user,
            ..Default::default()
        };
        let before = [t(100, 200, 100), t(0, 0, 0)];
        // CPU 0: 100 kernel (75 idle) + 100 user -> 25 of 200 in kernel mode.
        // CPU 1: no time passed.
        let after = [t(175, 300, 200), t(0, 0, 0)];
        assert_eq!(kernel_percent(&before, &after), Some(vec![12.5, 0.0]));
        assert_eq!(kernel_percent(&before, &after[..1]), None);
        assert_eq!(kernel_percent(&[], &[]), None);
        // This machine's own counters give sane shares.
        let a = wtm_sys::system::per_cpu_times().unwrap();
        let b = wtm_sys::system::per_cpu_times().unwrap();
        for k in kernel_percent(&a, &b).unwrap() {
            assert!((0.0..=100.0).contains(&k));
        }
    }

    #[test]
    fn command_lines_are_read_once_and_forgotten_on_exit() {
        let snap = Sampler::new().sample().unwrap();
        let mut cache = CommandLines::new();
        update_command_lines(&mut cache, &snap.processes);
        let me = snap
            .processes
            .iter()
            .find(|p| p.pid == std::process::id())
            .unwrap();
        assert!(!cache[&(me.pid, me.create_time)].is_empty());
        // Cached: an entry is not read again.
        cache.insert((me.pid, me.create_time), "cached".into());
        update_command_lines(&mut cache, &snap.processes);
        assert_eq!(cache[&(me.pid, me.create_time)], "cached");
        update_command_lines(&mut cache, &[]);
        assert!(cache.is_empty());
    }

    #[test]
    fn new_processes_are_looked_up_outside_the_lock_once() {
        let snap = Sampler::new().sample().unwrap();
        let data = Mutex::new(Data::default());
        let lookups = Lookups::fetch(&data, &snap.processes);
        assert_eq!(lookups.command_lines.len(), snap.processes.len());
        assert_eq!(lookups.image_paths.len(), snap.processes.len());
        lookups.apply(&mut data.lock().unwrap());
        let me = (std::process::id(), {
            let p = snap.processes.iter().find(|p| p.pid == std::process::id());
            p.unwrap().create_time
        });
        let d = data.lock().unwrap();
        assert!(d.image_paths[&me].to_lowercase().ends_with(".exe"));
        assert!(!d.command_lines[&me].is_empty());
        drop(d);
        let again = Lookups::fetch(&data, &snap.processes);
        assert!(again.command_lines.is_empty() && again.image_paths.is_empty());
    }

    #[test]
    fn another_accounts_network_program_is_not_opened() {
        let facts = |user: &str| wtm_core::control::ProcessFacts {
            user: Some(user.into()),
            ..Default::default()
        };
        let mut data = Data::default();
        for (key, user, path) in [
            ((std::process::id(), 1), r"PC\me", r"C:\Apps\rustwtm.exe"),
            ((8, 1), r"PC\me", r"\\server\mine\a.exe"),
            ((12, 1), r"PC\other", r"\\server\theirs\b.exe"),
        ] {
            data.facts.insert(key, facts(user));
            data.image_paths.insert(key, path.into());
        }
        // Whose it is cannot be read.
        data.image_paths
            .insert((16, 1), r"\\server\unknown\c.exe".into());
        let own = own_programs(&data);
        assert!(readable(r"\\server\mine\a.exe", &own));
        assert!(!readable(r"\\server\theirs\b.exe", &own));
        assert!(!readable(r"\\server\unknown\c.exe", &own));
        // While this window's own account is unknown, nothing remote is read.
        data.facts.remove(&(std::process::id(), 1));
        assert!(own_programs(&data).is_empty());
    }

    #[test]
    fn image_paths_and_icons_are_loaded_once() {
        let snap = Sampler::new().sample().unwrap();
        let data = Mutex::new(Data::default());
        let me = snap
            .processes
            .iter()
            .find(|p| p.pid == std::process::id())
            .unwrap();
        // Keep this independent of the number of apps competing for each
        // metadata refresh's small read budget on the developer's machine.
        update_image_paths(
            &mut data.lock().unwrap().image_paths,
            std::slice::from_ref(me),
        );
        let path = data.lock().unwrap().image_paths[&(me.pid, me.create_time)].clone();
        assert!(path.to_lowercase().ends_with(".exe"), "{path}");
        refresh_icons(&data);
        assert!(data.lock().unwrap().icons.contains_key(&path));
        assert_eq!(
            data.lock()
                .unwrap()
                .descriptions
                .get(&path)
                .and_then(Option::as_deref),
            Some("RustWTM task manager")
        );
        // Nothing new: no further work.
        let before = data.lock().unwrap().icons.len();
        refresh_icons(&data);
        assert_eq!(data.lock().unwrap().icons.len(), before);
        update_image_paths(&mut data.lock().unwrap().image_paths, &[]);
        assert!(data.lock().unwrap().image_paths.is_empty());
    }
}
