# Sensors and cooling

RustWTM 0.13.0 adds a dedicated Sensors & cooling workspace. Temperatures,
fan RPM, duty percentages, power, voltage, load and clocks are shown only when
the provider reports them. Unknown values stay unavailable; a real zero RPM
can mean fan-stop. Duty percentage is never labelled RPM.

## Setup

Release ZIP/MSI packages include `hardware/wtm-hardware.exe` and its license
notices. The helper is self-contained. For a development checkout:

```powershell
cargo build --workspace
./scripts/build-hardware.ps1
target/debug/wtm.exe sensors --json
```

The provider build needs the .NET 8 SDK or newer. It restores the committed
lockfile and pins LibreHardwareMonitorLib 0.9.6. For a release build, use
`-OutputDir target/release/hardware` after `cargo build --release --workspace`.
The helper is discovered beside the executable; debug builds also look in the
checkout's `target/debug/hardware`. No PATH search or arbitrary provider command
is accepted. When the helper is absent, the installed NVIDIA driver's
`System32/nvidia-smi.exe` supplies read-only GPU telemetry if available.

The GUI reads cached data from the service, or starts a dedicated read-only
worker in local mode. The CLI reads locally. Neither collection path runs on
the GUI frame or the governor's process-sampling loop. Discovery/update is
roughly every two seconds; device calls can take longer. Samples older than
ten seconds are marked stale and cannot authorize software fan control. A
collection error immediately clears cached readings and cooling status.

The pinned LibreHardwareMonitor library uses PawnIO for CPU and motherboard
features that need kernel access. The upstream project replaced WinRing0
before 0.9.6. The RustWTM ZIP and MSI ship the user-mode helper and library
notices. PawnIO-dependent sensors need a compatible PawnIO driver already
installed, a supported chip and administrator access. Without the driver
the library reads zeros, so CPU temperature, power, voltage and clock
readings are reported as unavailable, and the sensor notice names PawnIO
(install it from [pawnio.eu](https://pawnio.eu) or with
`winget install namazso.PawnIO`). The helper checks for the driver when it
starts: after installing it, restart the RustWTM service (or the
application when it runs without the service), or restart Windows.
When a running helper fails to return a report, the reader closes the
connection and schedules a new launch.
[Upstream driver change](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/pull/1857) ·
[Pinned PawnIO source](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/blob/3d331e3370efb858411f19511373eff65a218701/LibreHardwareMonitorLib/PawnIo/PawnIo.cs)

## Temperature alerts

Settings → This window → *Notify when a temperature stays above* is off by
default. On, it sends a Windows notification when a device stays at or above
its limit for the chosen time (60 s by default), and another when it has
stayed back below for that time (at least 30 s). The limits start at 90 °C for
the CPU, 85 °C for the GPU, 70 °C for SSDs and 55 °C for hard drives. They are
starting points, not the manufacturer's: some processors reach 95 °C by design
under full load. The row shows the current temperatures while alerts are on;
a CPU or GPU shown as unavailable cannot raise an alert.

Each device is judged by one temperature: the hottest CPU reading, the GPU
core and the drive's own (composite) temperature. The CPU's distance to its
limit, a drive's warning and critical limits, and the GPU's hot spot and
memory junction, which run hotter by design, do not count. Every device is
followed by itself, also two of the same model.

The sensors are read every 5 s, also while the window waits in the tray. This
keeps the sensor helper running, and may keep a hard drive from going to
sleep. A reading older than ten seconds, a device missing from a reading or
more than 15 seconds between readings (such as a sleeping PC) restarts the
wait and never raises or ends an alert. After an alert ends, the device stays
quiet for five minutes.

Events and the Performance charts' event markers list the last 50 notices
with *Sensors* as their source. At most three notifications are shown per
reading, and the tray menu's *Notifications* switch silences them all. The
alerts run in the RustWTM window, also in the tray, and stop when it exits.
They change nothing: fans stay as they are.

## Controls

Only actual provider control channels appear. A channel must allow at least
30% duty and a 100% emergency request; named pump channels are disabled.
Channel labels do not establish physical wiring: a motherboard header connected
to a pump may still be labelled as a fan by firmware.

To apply a manual setting or curve, use an elevated RustWTM window connected to
the matching service, switch the service to enforcing, choose a real temperature
source and confirm the physical change. Enforcing also enables the configured
process policies. Editing controls or reopening the program applies nothing.
Profiles are saved as GUI drafts, while active control is session-only in the
service. Hardware automatic explicitly requests the provider's default mode.
Entering monitoring discards active fan profiles and requests hardware defaults.
Switching back to enforcing requires applying the desired profile again.

Curves have 2–12 ordered temperature points and nondecreasing duties. Upward
changes are immediate; decreases use a 3% deadband and at most five percentage
points per second. At the selected critical temperature (60–95 °C), both manual
and curve modes request 100%. Missing, nonfinite or stale temperature and a
missing or no longer eligible channel cause the service to request hardware
defaults. Explicit profile requests and errors appear in Events.

While the helper runs (the Sensors page is open or a fan is controlled), the
service also logs lasting changes in Events and in recorded incidents: sensor
reading failing and resuming, and a controlled fan going back to hardware
automatic because a temperature or channel is unavailable, failing, or coming
back under software control. A change is logged once it has lasted three readings
(about six seconds), so the logged time is up to that much after the change; a
change shorter than that is not logged. A restarted helper starts without a
known state, so its first normal reading logs nothing. Nothing is logged while
the helper is stopped. A replacement for an idle helper starts without readings
and publishes only its own samples.

The provider records a rollback lease before writing to a device, renews it on
each accepted duty request and attempts defaults after eight seconds without
renewal. Each lease follows the control instance that received the duty. If
a channel starts reporting a different control instance, the helper restores
the previous one before accepting software control on the replacement.
It retries failed expiry restores while running, and also attempts
restoration on closed input and normal shutdown. At shutdown the helper retries
failed restores once and returns an error exit status if any lease remains.
When closing the helper, the Rust client can retry a failed restore once within
its two-second reply budget.
The watchdog shares the hardware-operation lock. A hung device API, forcibly
terminated helper, driver failure or OS failure can prevent restoration.
Firmware thermal protection remains necessary for hardware fail-safe behavior.

## Validation on this workstation

Read-only live discovery found NVIDIA GeForce RTX 5080 and AMD integrated
graphics on an ASUS ROG STRIX B650E-E / Ryzen 9 9950X3D system. LibreHardwareMonitor
reported GPU temperature, memory-junction temperature, power, voltage, clocks,
fan RPM and three GPU control channels. The non-elevated probe correctly
reported those channels as read-only. Detailed CPU/board driver access was not
validated. No physical fan duty was changed.

Automated checks cover finite values, freshness, curve validation/interpolation,
thermal override, smoothing, protocol reply correlation, UI gating/confirmation
and fake-control lease deadlines/rollback retries. They cannot establish the
mapping, acoustic response or recovery behavior of a physical channel.

Before claiming write support on a hardware model, record manual/curve response,
measured RPM, hardware-default restoration, stale/missing temperature, service
disconnect and lease expiry on that model. Physical write/crash recovery,
MSI installation/upgrade and CPU/motherboard driver compatibility remain
separate release gates.

Upstream references: [LibreHardwareMonitor](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor),
[IControl bounds and defaults](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/blob/master/LibreHardwareMonitorLib/Hardware/IControl.cs).
