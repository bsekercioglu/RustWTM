# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- **Alerts of your own**: a rule can now just tell you, such as "Chrome uses
  more than 8 GB for 10 minutes", without limiting or ending anything. *New
  alert* in the rule editor starts one, and it can add up all processes of an
  app. Alerts also work in Monitoring only. In `config.toml` this is the
  `"notify"` action and `when.total`.
  [Details](docs/configuration.md#alerts)
- **Disk use in App history**: each program's bytes read and written are
  recorded every minute, shown as a sortable column and as a graph of the
  selected program, and listed by `wtm history` and the AI assistant's
  history tool. As in the process list, the numbers are what Windows counts
  per process, so they include network and device I/O. Minutes recorded by
  earlier versions show none.

### Changed

- IPC protocol 21: a 0.43 window and a 0.44 service refuse each other until
  both are updated (the MSI updates both).

## [0.43.0] - 2026-12-23

[Release scope and validation](docs/0.43.0-review.md)

### Added

- **Desktop monitor**: Settings > This window can show a small window with
  live CPU, memory, GPU, disk and network readings that stays open while
  RustWTM is in the tray. Choose the readings, a column or one row, and
  whether it stays above other windows; drag it anywhere, and double-click it
  to open RustWTM. Off by default.
- **Several processes at once**: in the process list, Ctrl+click adds a row
  to the selection or takes it out, Shift+click or Shift with the arrow keys
  selects a range, and Ctrl+A selects every listed process. Right-click the
  selection to end, suspend or resume all of it, or change its priority or
  efficiency mode. Delete always asks first when several are selected.
- **Marks beside program names**: the process list marks 32-bit programs,
  programs without a digital signature or with one this PC does not trust,
  and programs whose file was changed after it was signed. Signatures are
  checked on this PC at low priority, without going online. Store apps, and
  files whose signature cannot be told, get no mark. The marks inform; they
  do not protect against malware. Settings > Process workspace turns them
  off.

### Changed

- **Recorded incidents show the time**: the graph's time axis shows the local
  date and time instead of the seconds since the first recorded moment.
- **README**: short clips of the main features and a comparison with Windows
  Task Manager. Release screenshots of Overview, Processes and Performance
  show a lifelike, made-up PC.

### Fixed

- **Programs whose folder leads to another computer**: reading a running
  program's icon and version opened its path as it was. A folder replaced by
  a link to another computer after the start would have sent that computer
  this account's sign-in. Links are now looked at first, and such a file is
  not opened. Programs on a network or removable drive keep their icon and
  version when your own account runs them; another account's show a plain
  icon.

## [0.42.5] - 2026-12-20

[Release scope and validation](docs/0.42.5-review.md)

### Fixed

- **Rule actions that failed**: a rule acts once per process, so a setting
  Windows refused at that moment (a priority, efficiency mode, a cap) stayed
  unapplied for as long as the process ran, while the rule counted as done.
  Settings that an automatic source (rules, the governor, insights, game
  mode) still asks for are now tried again on the following ticks, with the
  gap doubling up to 64 ticks while they keep failing; a later success is
  logged. A limit set by hand that failed is reported and dropped, so it
  does not take effect later.
- **Ending stuck swarms after a clock correction**: when the clock was
  slow as the service started (before time sync) and was corrected later,
  copies started afterwards never counted as running long enough, so
  `[swarm] end_after_mins` ended nothing until the service restarted. Ages
  now follow each process from when RustWTM first saw it; setting the clock
  forward still cannot make copies look old enough to end.

## [0.42.4] - 2026-12-20

[Release scope and validation](docs/0.42.4-review.md)

### Added

- **Run without a tray icon**: Settings → This window → *Show the tray icon*
  turns the notification-area icon off (#28). Closing the window still keeps
  RustWTM running when *Keep running in the tray* is on, and so does a start
  at sign-in; starting RustWTM again or the global shortcut shows the window.
  The number icons go with it. The same page now has the *Notifications*
  switch and an *Exit* button, which were only in the tray menu. If Windows
  refuses an icon that is turned on, closing still quits as before, so the
  window cannot be lost.

## [0.42.3] - 2026-12-19

[Release scope and validation](docs/0.42.3-review.md)

### Changed

- **Catppuccin Frappé charts and states**: in the Frappé theme, charts,
  gauges, resource names and status colors use the palette's own hues (CPU
  Blue, memory Mauve, GPU Green, receive Teal, send Peach, disk read
  Sapphire and write Maroon; Green, Yellow and Red for good, warning and
  error) instead of the Dark ones (#24). Small text keeps the palette's exact
  color where it is readable as it is, and is lifted toward white only where
  it would fall short of 4.5:1. The other themes keep their colors.

### Fixed

- **Core placement hold**: an app that ran for less than its `hold_secs`
  and then exited could still start a `[[separate]]` split, or keep other
  apps off `[[reserve_cores]]` cores, while it was gone; the time after it
  left was counted as running. Only time it actually ran counts now.
- **Core placement shares**: with four or more separated apps, a heavier
  weight could get fewer cores than a lighter one when rounding overshot
  (5 cores for weights 7, 6, 1, 1 gave 1, 2, 1, 1). The core is now taken
  back from the member furthest above its exact share.
- **App limits after a failed job**: when the job for a `[[limits]]` budget
  could not be created, the processes already running were never tried
  again and ran without the limit until they exited. They are tried again
  every tick now, with one warning until it works. A process that cannot
  be added for another reason is counted as outside the budget, as
  sandboxed ones are, instead of looking like it is held to it.

## [0.42.2] - 2026-12-18

[Release scope and validation](docs/0.42.2-review.md)

### Added

- **Catppuccin Frappé theme**: Settings > Appearance and the first-run
  setup offer a fifth theme, Catppuccin Frappé, with the palette's blue-grey
  surfaces and text (#24). The page sits on Mantle, cards and menus on Base,
  and controls on the Surface shades. The chosen accent color still marks
  selection, focus and links. Text, weak text, links and small text in a
  resource or state color keep 4.5:1 contrast on its cards and rows. Chart
  and status colors keep their Dark hues for now.

### Fixed

- **Containers with no ports no longer hide the whole list**: the Containers
  page reported "Docker is unavailable" with "Invalid Docker container list"
  when the Engine sent `"Ports": null` for a container, as it does for a
  Compose service whose image exposes no ports (#27). Empty fields sent as
  `null` now read as empty, and a container the Engine describes in a shape
  RustWTM does not expect is left out instead of rejecting every container.

## [0.42.1] - 2026-12-18

[Release scope and validation](docs/0.42.1-review.md)

### Fixed

- **Efficiency mode state on Windows 10**: The state of a process's EcoQoS
  could not be read there, because the documented query arrived in Windows 11
  and Windows 10 rejects the class as an invalid parameter. The native
  `ProcessPowerThrottlingState` query answers the same structure on Windows 10,
  so `wtm info` and the Efficiency mode column report the real state there too.
  Where neither call can answer, the previous error and the previous `n/a`
  display stay (#10).
- **Task Manager replacement while running as administrator**: Ctrl+Shift+Esc
  starts a medium-integrity copy, and Windows blocks that copy from showing or
  focusing the window of the copy running as administrator (UIPI), so the
  hotkey silently did nothing. The copy now hands the wake request to the
  administrator launch task, whose elevated copy raises the window. A copy
  the task itself started does not ask it again, so a task that gives no
  administrator rights cannot start copies in a loop. With the
  administrator preference off, the direct wake is unchanged (#9).

## [0.42.0] - 2026-12-17

[Release scope and validation](docs/0.42.0-review.md)

### Added

- **Hide System Idle Process**: Settings > Processes has a switch that
  hides the System Idle Process on its own. It has no program file, so
  "Also hide these programs" could not name it, and "Hide system
  processes" hides every Windows process with it (#22).
- **Chinese Toolkit**: The Toolkit page, its tables, the Windows tweaks and the
  Defender results are translated into Simplified and Traditional Chinese
  instead of falling back to English.
- **Accent color presets and custom color picker**: Settings (Appearance and
  Window) now let you choose from curated accent color presets or pick a
  custom RGB color for UI highlights, selection and focus while keeping status
  colors fixed and enforcing 4.5:1 text contrast across Light, Dark and OLED
  themes.
- **Windows accent color sync**: Settings now include a **Windows accent**
  option that follows the active Windows system accent color and updates
  automatically on `WM_DWMCOLORIZATIONCOLORCHANGED` / `WM_SETTINGCHANGE` or
  when the window regains focus.

### Changed

- **Pinned Settings entry**: The Settings button now stays anchored at the
  bottom-left corner of the navigation sidebar instead of scrolling out of
  view with the rest of the navigation list, in both expanded and icon-only
  layouts.
- **Permission refusals say what to fix**: when "Always open RustWTM as
  administrator" or the Ctrl+Shift+Esc replacement refuses a folder, the
  message now says how much access the account has (such as full control),
  that only administrators, SYSTEM and TrustedInstaller should have it, and
  that reducing the entry to read and execute fixes it (#8).

### Fixed

- **A file name can no longer hide a Defender threat**: the Defender scan read
  "could not scan" from any output that contained the words `Failed with hr`,
  and the output repeats the scanned path, so a file called `Failed with hr.exe`
  turned a detection into "could not scan". Only MpCmdRun's own lines, at the
  start of a line, count now.
- **Toolkit text follows the language setting**: Table headers, counters,
  status pills, cleanup categories and tweak names and descriptions are taken
  from the locale catalog instead of being built as English sentences in code.
- **Non-ASCII network adapter names**: PowerShell output is now decoded as
  UTF-8, so an adapter called `以太网` no longer shows up as replacement
  characters.
- **A scan that never ran is not a threat report**: When another security
  product has stopped Windows Defender, `MpCmdRun.exe` exits with code 2 after
  `Failed with hr`, which used to be reported as a detected threat. The Toolkit
  now checks that Defender is running and reads the tool's own output, so it
  says nothing was scanned instead.
- **Sensors name the missing PawnIO driver**: CPU temperature, power,
  voltage and clocks are read through the PawnIO driver. When it is not
  installed, the library reads zeros without an error, so the effective
  and average clocks showed 0 MHz as if measured. These readings now show
  as unavailable. The notice says that PawnIO is missing and how to install
  it (then restart the RustWTM service or Windows), and no longer appears
  when the driver is present. Without
  administrator rights it asks for those instead of always pointing to the
  service (#19).
- **The rescue core speaks your language**: The "CPU overloaded"
  notification stayed in English in every language. The service now sends
  two whole sentences, one for dry run, with only the processor numbers as
  a value, and the catalog translates both (#21). The event-log lines that
  say the rescue core's CPU was handed back are translated as well, reason
  included.
- **Service messages translated**: Nineteen more messages from the service
  had no translation, so they showed in English: lifting app limits, game
  mode, program blocking, reloading the configuration, blocking a program's
  network, cooling, restoring after an automatic action and three Telegram
  messages. Each now has its template in all 26 languages. The cooling
  message names the mode in words instead of its internal name.
- **System Toolkit translated**: The toolkit page, the Store and desktop app
  lists showed 78 texts in English in every language, including common
  words such as All, Delete and Reason that other pages share. Their counters
  ("3 suspicious", "12 apps", "Applied 2 tweaks") and the "Select all" button
  were written in English too; percentages now follow the language.
- **System Toolkit content translated**: The texts the toolkit takes from
  the core stayed in English: the 21 Windows tweaks and their groups, the
  cleanup categories, risk levels and reasons, Defender results, what a
  remediation did, repair results and task errors. All 112 now have an
  entry in the 26 languages, and a test fails when a new tweak or cleanup
  category has none.
- **Translation checks**: The test that every looked-up text has a catalog
  entry now reads every source file instead of a hand-kept list, which had
  left 23 files unchecked. A new test fails when an entry keeps the English
  text in every language.

## [0.41.6] - 2026-12-09

[Release scope and validation](docs/0.41.6-review.md)

### Fixed

- **Runs without the Visual C++ Redistributable**: The programs now carry
  the C runtime they need instead of loading `VCRUNTIME140.dll`. On a
  Windows without the Visual C++ Redistributable the service could not
  start at all, so installing failed with error 1920 (#11).
- **Service start no longer waits on the data folder check**: The service
  now tells Windows it is starting before it checks and secures its data
  folder, instead of after. A slow check on a large folder could otherwise
  run into Windows' 30-second start limit, which makes an installation roll
  back with error 1920.
- **App capability entries no longer fail the permission checks**: The
  checks on who may change a program or folder (administrator startup,
  the Task Manager replacement, the Windows PowerShell path and the
  service's own folders) ignore access entries for app packages and their
  capabilities (SIDs starting `S-1-15-2-` or `S-1-15-3-`). Windows
  lets an app container do only what its user may also do, so such an
  entry gives nobody a right they lack without it. One on `C:\` made the
  Windows PowerShell path untrusted (#8).

## [0.41.5] - 2026-12-08

[Release scope and validation](docs/0.41.5-review.md)

### Changed

- **Permission refusals say what is at fault**: When administrator startup,
  the Task Manager replacement or the Windows PowerShell check refuses a
  program because someone other than SYSTEM, Administrators or
  TrustedInstaller could change it, the message now adds a line naming the
  first file or folder at fault and why, such as its owner or the account
  allowed to change it. The check itself is unchanged.

### Fixed

- **Window left on a disconnected monitor**: After undocking, or any change
  of monitors while RustWTM ran, showing its window from the tray, a second
  start, the global shortcut or an alert brought it back where it was, on a
  monitor that was gone, until RustWTM was restarted. When too little of its
  title bar lies on a connected monitor to grab it, the window is now moved to
  the middle of the primary monitor first, shrunk to fit if larger. A
  maximized window is maximized again on the primary monitor, and a minimized
  or maximized one restores to the moved position (#7).

## [0.41.4] - 2026-12-05

[Release scope and validation](docs/0.41.4-review.md)

Fixes found by an evidence-led audit: every fix below was first reproduced
by a test on 0.41.3, and nearly all are covered by a test now.

### Changed

- **Stricter kill and rule guards**: A `[[kill]]` entry or a `[[rule]]`
  that ends programs, whose name matches every program, is refused when its
  command line is only wildcards with a `*` (such as `?*`), as `**` already
  was. A rule with `cpu_cap_relative` now needs `when.cpu_above` above 0.
  A configuration that relied on either is not loaded; the previous one
  stays in force.
- **Cleanup and junctions**: A cleanup folder that is itself a junction or
  link (for example a cache moved to another drive) is skipped, like the
  links inside cleanup folders already were.

### Fixed

- **Process trees**: Ending the tree of a protected process (such as
  `wtm kill -t services`) no longer ends the processes under it.
- **Disk cleanup**: A cleanup folder that was a junction could lead the
  cleanup to delete files in the folder it pointed to.
- **Windows tweaks**: A tweak that failed partway (an administrator-only
  setting without elevation) left the settings it had already changed
  without a backup, so they could not be undone. A tweak that changed
  nothing no longer offers an undo.
- **Security scan**: A system process name in a folder such as
  `C:\WindowsUpdate` was taken as inside the Windows folder, and a folder
  next to RustWTM's own as RustWTM; both are judged by whole folder names
  now.
- **Secrets and names leaving the PC**: Quoted secret values
  (`--password="…"`, `Password='…'`) are masked; the assistant's default
  question about a process masks the account name like the facts; the
  support bundle hides process names that contain spaces or start a
  longer name, and no longer quotes the configuration file through a
  failed reload's event.
- **Core placement**: A strict `[[pin]]` on the cores another entry had
  already given the app now applies hard affinity, and a separation group
  no longer gives a lighter-weighted app more cores than heavier ones.
- **Telegram bot**: A batch of long alerts, or a reply echoing a long
  process or service name, could exceed Telegram's limit and was never
  sent; CPU that could not be measured showed as `NaN%`.
  `telegram.toml` errors on a key at the start of a line named the line
  before it.
- **Processes**: A user row's PID and start time came from an arbitrary
  app instead of the user's oldest process; an app row was labelled
  Suspended when only its oldest process was, and Not responding only when
  its oldest process was.
- **Display**: Sizes and bit rates just under the next unit read as
  `1024 KiB` or `1000 kbit/s`; integrity levels between the known ones
  sorted above Protected; a search that hid every package update said all
  packages were up to date.
- **Documentation**: `protect_foreground` is documented under
  `[governor]`, where it is read.

## [0.41.3] - 2026-12-01

[Release scope and validation](docs/0.41.3-review.md)

Makes the RAM Cleaner one click away, keeps the process inspector and
navigation at widths they can be read at, and shows when a table or list
has columns past its right edge.

### Added

- **Free memory from anywhere**: A **Free memory now** button in the
  status bar and a tray menu item trim the working sets of running apps
  without opening the Toolkit, and report what was freed as a
  notification. Right-clicking the button opens the RAM Cleaner, and
  Quick navigation finds Toolkit tools by name (such as "ram cleaner")
  and opens their subtab.
- **More columns indicator**: Tables and inspector lists that are wider
  than their space (Processes, Ports, Kill list, Limits, Find, Governor's
  managed processes, and the inspector's Threads, Handles, Windows,
  Environment, Memory map, and Security groups and privileges) fade their
  cut edge and show a **More columns** button that
  scrolls to the hidden columns. On a narrow or one-row list the button
  shows only its arrow.

### Changed

- **Process inspector width**: The inspector can no longer be dragged
  narrower than 300 px, wider than 640 px, or so wide that the process
  table falls below 420 px. Dragging its edge toward the window edge shows **Release to
  close**, and releasing there hides the inspector. In a narrow window the
  navigation collapses to its icon rail before the inspector or the table
  is squeezed.

## [0.41.2] - 2026-11-27

[Release scope and validation](docs/0.41.2-review.md)

Adds the System Toolkit workspace (Risk Scan, Disk Cleanup, RAM Cleaner,
Scheduled Tasks, reversible Windows Tweaks, and Repair & Network with live
adapter IP/DNS inspection), CLI counterparts, and visual upgrades across
Installed Apps, Overview, Services, Startup, Users, Network, Ports,
Containers, and Events.

### Added

- **System Toolkit (`Toolkit` tab & CLI)**:
  - **Risk Scan & Quarantine**: Contextual risk heuristics (system-process
    masquerading, unsigned binaries in high-risk folders, double-extension
    files, non-Microsoft scheduled tasks, and security policy checks),
    on-demand Microsoft Defender file & quick scans (`MpCmdRun.exe`),
    quarantine flow, and right-click Defender scan from `Processes`.
  - **Safe Disk Cleanup**: Dry-run size scan and categorized cleanup (Temp,
    CBS/DISM/WindowsUpdate logs, GPU shader caches, Explorer thumbnails,
    browser caches, developer caches, and Recycle Bin via `wtm-sys`) with
    reparse-point and file-age guards.
  - **RAM Cleaner**: System-wide working-set trimming with live RAM ring
    gauge, sparkline, Before/After/Freed comparison cards, and per-process
    memory reduction breakdown.
  - **Scheduled Tasks**: Filterable, sortable Windows Task Scheduler view
    with enable/disable switches.
  - **Reversible Windows Tweaks**: Curated privacy, ads/AI, performance,
    appearance, and Edge tweaks with Windows 10/11 filtering, JSON backup
    and rollback, and one-click recommended/revert actions.
  - **Repair & Network**: Live network adapter & IP/DHCP/DNS inspector,
    Flush DNS, Renew DHCP IP, Network Reset, Time Sync, SFC/DISM, DNS
    profile switcher, and System Restore Point creation.
  - **CLI**: `wtm clean [--apply] [--ram]`, `wtm risk scan|defender`,
    `wtm tasks list|enable|disable`, `wtm tweaks list|apply|undo`, and
    `wtm repair net-info|flush-dns|renew-ip|sfc|dism|net-reset|time-sync|dns|restore-point`.
  - **Locale validation**: Added `scripts/ci/check-locales.py`.

### Changed

- **Installed Apps (`Desktop apps`, `Store apps`, `Package updates`)**:
  Replaced flat lists and collapsing headers with sortable full-width
  tables, summary counters, proportional size bars, bloatware filtering,
  direct Store package removal (`Remove-AppxPackage`), and switches.
- **Consistent visual badges**: Added shared `theme::pill` badges across
  `Overview`, `Toolkit`, `Users`, `Services`, `Startup apps`, `Network`,
  `Ports`, `Containers`, and `Events`.

## [0.41.1] - 2026-11-27

[Release scope and validation](docs/0.41.1-review.md)

Fifty reliability, numeric-sanitization, overflow-safety, and policy/UI
hardening fixes across all workspace crates.

### Fixed

- **Non-finite and negative metric sanitization**: Guarded CPU, GPU, disk,
  network, I/O, sensor, and rate calculations and display formatting
  against `NaN`, `Infinity`, and negative values across `wtm-core`,
  `wtm-sys`, `wtm-policy`, `wtm-ipc`, `wtm-service`, `wtm-cli`, `wtm-ai`,
  and `wtm-gui` (including incident frames, IPC `SystemPoint`, Telegram
  reports, AI tool summaries, CLI tables, service history series,
  governor/reserve/kill/game-mode ticks, overview, resource strip,
  device history, and container history).
- **Integer overflow and boundary safety**: Replaced unchecked `u64` /
  `u32` / `Duration` arithmetic with saturating or checked operations in
  process sampling, disk scan assembly, memory composition/map totals,
  thread CPU totals, job accounting, and startup/port/Docker parsing.
- **Policy, redaction, and UI correctness**: Fixed rule/insight edge
  cases, AI redaction and support-bundle handling, i18n/theme/alert
  behaviors, and service limit/history/Telegram edge cases.

## [0.41.0] - 2026-11-24

[Release scope and validation](docs/0.41.0-review.md)

The CPU history graph names the busiest process of each sample.

### Added

- The CPU history graph shows the process that used the most CPU at the
  hovered or selected measurement when process data is available
  ([#4](https://github.com/RustWTM/RustWTM/issues/4)).

## [0.40.0] - 2026-11-24

[Release scope and validation](docs/0.40.0-review.md)

An OLED theme, steadier CPU and container alerts, and a show / hide
shortcut that restores a minimized window.

### Added

- An **OLED** theme next to System, Light and Dark. It uses true-black
  surfaces, near-black controls and no flyout shadows while keeping the
  resource palette and brand accent unchanged.

### Fixed

- The CPU alert counts a high load, and the calm time before it closes
  by itself, from the start again after a gap in monitoring or a switch
  between local and service sampling; a stricter threshold restarts the
  count too. A repeated reading of the same sample no longer counts toward
  the alert.
- The global show / hide shortcut brings back a minimized RustWTM window
  instead of hiding it, and leaves the window above others only while
  Always on top is on. A shortcut press while RustWTM closes is ignored.
- Opening RustWTM right after it started in the tray, for example with
  a second start, keeps the window open. It could hide again at once.
- Closing, snoozing or holding a CPU alert acts only on the alert that
  was shown. A click that arrived just as the alert closed by itself could
  close or hold the next alert instead.
- Container alerts count a high load from the start again when a
  container was missing from a partial Docker listing, after container
  alerts were turned off and on, or after RustWTM switched to another
  Docker endpoint with the same context name. A changed CPU or memory
  limit restarts only that resource's count.

## [0.39.2] - 2026-11-23

[Release scope and validation](docs/0.39.2-review.md)

Closing a minimized window keeps RustWTM in the tray.

### Fixed

- Closing RustWTM while it is minimized, for example from the taskbar,
  keeps it running in the tray as the close button does. It quit
  instead.

## [0.39.1] - 2026-11-22

[Release scope and validation](docs/0.39.1-review.md)

The close button works again after a second start.

### Fixed

- The close button hides RustWTM to the tray again after RustWTM was
  started a second time to bring back its window; it did nothing then
  ([#5](https://github.com/RustWTM/RustWTM/issues/5)).

## [0.39.0] - 2026-11-22

[Release scope and validation](docs/0.39.0-review.md)

Safer fan control, service data that follows the connection, and
restores that are kept until they succeed.

### Changed

- When the window loses the RustWTM service it works locally until the
  service is back, and no longer shows the previous service's
  configuration, kill list, Telegram settings, recorded history or
  incident replay. They are loaded again from the service it reconnects
  to; unsaved Telegram edits are discarded then.
- Switching the service to monitoring ends software fan control at once
  and asks the hardware for its defaults. Apply the fan profile again
  after switching back to enforcing.

### Fixed

- A Telegram save or test message started before the connection to the
  service changed is no longer sent to the service that answers now.
- `wtm` and the window say which side to update when the installed
  service speaks another protocol version: the installed package when
  the service is older, `wtm.exe` from the service's release when it is
  newer.
- Sizes such as `1.5G` are computed exactly instead of in floating point,
  and a size larger than the maximum byte count is refused instead of
  being cut down to it.
- A failed sensor reading no longer leaves the previous readings and
  cooling state shown as current. A fan whose channel disappears or is
  no longer eligible goes back to hardware automatic.
- The hardware helper is started again when it answers a reading without
  a report. When a fan channel reports a different control, the previous
  control is given back to the hardware before the new one is driven.
  On shutdown a failed fan restore is tried once more, and the helper
  exits with an error if a fan is still under software control.
- App power keeps a power plan restore pending while the active plan
  cannot be read, instead of restoring without knowing whether you chose
  another plan; a request that fails to switch keeps the previous one in
  force and named; and a new request is served while a plan you chose
  is kept.
- Core placement keeps a failed restore and retries it on the next pass
  instead of forgetting it, and when an update fails it keeps the record
  of the last placement that worked, so that one is still given back.
- The file locks page and incident replay no longer show a late result
  for an earlier path or an earlier service connection.
- `install.ps1` stops when it cannot remove the previous version's
  directory instead of copying over it, and `uninstall.ps1` removes the
  service's executable and itself last, so a removal that fails half way
  can be run again.

## [0.38.2] - 2026-11-20

[Release scope and validation](docs/0.38.2-review.md)

### Fixed

- Turning on *Always open RustWTM as administrator* no longer fails with
  "Windows Task Scheduler request timed out" on a slow or freshly started
  machine: Windows PowerShell gets 60 seconds instead of 15 to register,
  remove or start RustWTM's administrator tasks.

## [0.38.1] - 2026-11-20

[Release scope and validation](docs/0.38.1-review.md)

Fixes found by running App power against a real power plan, and a safer
PowerShell uninstaller.

### Fixed

- Game mode no longer reports switching to High performance and back
  when that plan is already in use; nothing is switched, saved or
  logged then.
- After you chose another power plan while an App power entry was
  active, a game starting next got no power plan; it now switches as
  usual and gives your plan back afterwards. The *App power* page no
  longer names RustWTM's plan once you chose another.
- The PowerShell uninstaller verifies the service's executable path and
  closes only programs from the selected installation. A native removal
  or cleanup failure stops teardown before files or shortcuts are removed.
  Paths containing brackets are handled literally, and a failed launch
  cleans up the temporary uninstaller.

## [0.38.0] - 2026-11-19

[Release scope and validation](docs/0.38.0-review.md)

Ideas taken from Process Lasso: a power plan and keep-awake per app, and
lower I/O and memory priority in rules.

### Added

- **App power** ([design and measurements](docs/app-power.md)): a page
  under *Protect* and `[[while_running]]` entries that, while one of their
  programs runs, switch to a chosen power plan and keep the computer, or
  the computer and the screen, awake. The plan in use before comes back
  when the programs exit, unless you chose another one meanwhile; a crash
  never leaves the machine on another plan. Game mode's plan comes first.
- Rule actions `io_priority` and `memory_priority`: lower a program's disk
  and network I/O priority, or how long Windows keeps its standby memory.

### Changed

- Game mode's High performance plan goes through the same owner as the
  App power entries, so the two never undo each other's plan.
- IPC protocol 20: a 0.37 window and a 0.38 service refuse each other
  until both are updated (the MSI updates both).

## [0.37.1] - 2026-11-19

[Release scope and validation](docs/0.37.1-review.md)

Fixes from the 0.37.0 visual review.

### Changed

- The Cores page's *Why* column, the plan's notes, the service's event
  lines and `wtm cores` name entries as the page does (*keep apart*,
  *reserve cores*, *keep on cores*), not by their `config.toml` table
  names.
- Governor and the Cores, Limits, Kill list and Rules hints name the mode
  as Settings does: *Monitoring only* and *Enforcing* instead of
  *Dry-run*.
- The Cores entry table shows its edit and delete buttons first.
- Telegram settings say that a standard build only reports.
- Clearer wording for the *Hard affinity* and *Include the programs it
  starts* switches and the line about processes left alone; the Cores
  page's translations corrected in every language (among them Turkish
  *Çekirdek kuralları* and *Çekirdek tahsis et*, German *Effizienzkerne*,
  and one word each for "reserve" and "save" in Bengali and Swahili).

### Fixed

- In a narrow window the status bar keeps the CPU and memory numbers in
  every language: the summary drops the word "Memory", then the total,
  before it is cut; *Run new task* and *Restart as administrator* become
  icons; and the age of current data is left out (data out of date still
  says so).
- Docker memory values use the language's decimal separator.

## [0.37.0] - 2026-11-19

[Release scope and validation](docs/0.37.0-review.md)

Core placement: keep an app on chosen cores, keep apps apart while they
run together, or reserve cores for one app while it runs. Telegram reports
only in standard builds and Memory Guard is opt-in in new configurations.
IPC moves to protocol 19: update the service and the window together (the
MSI does both).

### Added

- **Core placement** ([design and measurements](docs/core-placement.md)).
  `[[pin]]` keeps an app on chosen cores: processor numbers (`"0-3,8"`),
  a tier (`"performance"`, `"efficient"`) or a count of the fastest
  physical cores. `[[separate]]` splits the cores between apps that run
  together, by weights, the first app getting the fastest cores, and gives
  them back when one exits. `[[reserve_cores]]` keeps cores for one app
  while it runs and everything else off them. The service writes Windows
  CPU Sets (hard affinity for `strict` entries), by physical core, after
  the rescue core; programs an app starts count as part of it, since
  Windows does not pass CPU Sets on to them. A process that chose its own
  processors is left alone. Every write is recorded, so a restart after a
  crash gives the cores back.
- A **Cores** page under *Protect*: the processors as tiles with who holds
  each, the processes placed and why, and an editor for *Keep on cores*,
  *Keep apart* and *Reserve cores* that previews an entry on the apps
  running now before it is saved. In all 26 languages.
- `wtm cores` shows the service's plan under the processor layout;
  `wtm cores explain <pid>` says why a process has its processors.

### Changed

- IPC protocol 19: the status carries the core plan. A 0.36 service and a
  0.37 window refuse each other until both are updated.
- The rescue core is applied through the core plan: pinned and separated
  apps move off it too while it is engaged.
- Standard builds now limit Telegram to reporting. A service built with
  `telegram-control` requires local opt-in and an allowed private chat for
  system actions. Process arguments are excluded from Telegram's `/info`.
- Telegram checks for configuration changes before handling polled updates.
  Confirmation buttons enforce their five-minute deadline and belong to the
  original chat and message.
- Memory Guard is opt-in in new configurations. Existing explicit settings
  are retained. See the [working-set measurements](docs/memory-guard.md).
- The [installation guide](docs/installation.md) uses a versioned MSI,
  checksum and release workflow attestation. The README links to these release
  notes and the product guides. The MSI includes the installation, usage,
  configuration, Memory Guard and Telegram guides.
- The PowerShell installer checks the registered service path before an
  upgrade and selects running programs by their exact executable paths.
  Portable downloads default to the user profile and ask users to close
  running programs in the target directory.

## [0.36.4] - 2026-11-19

[Release scope and validation](docs/0.36.4-review.md)

The layout details left from the 0.36.2 review, singular counts in the
remaining catalogs, and numbers in the service's messages. IPC stays at
protocol 18, so a 0.36.x service and a 0.36.4 window work together.

### Fixed

- The status bar kept to one line only on wide windows: on a compact one
  its last action and the message wrapped to a second line. The actions
  now keep their place at the right, the CPU and memory summary is
  shortened first, and a message moves below only when its start does
  not fit beside them.
- *More below* covered the last row and its buttons when less than a row
  was left; its button now shows only while more than a row is hidden,
  and the faded edge says the rest.
- Tables that scroll sideways cut their last column at the edge with
  nothing to say it goes on; the side with columns beyond it fades.
- Numbers in the service's messages kept their decimal point in every
  language ("durchschnittlich 12.5% CPU"); they take the language's sign
  ("12,5%").
- A count of one took the plural noun or verb in Swahili, Hindi, Marathi,
  Gujarati, Punjabi, Telugu, Tamil and Kannada; the singular of the
  well-known tools line says "or" in those and in Bengali, Filipino,
  Indonesian, Vietnamese, Japanese, Korean and Chinese.

## [0.36.3] - 2026-11-19

[Release scope and validation](docs/0.36.3-review.md)

A fix for the memory map of a process that has just started, and three
display details left from the 0.36.2 review. IPC stays at protocol 18, so
a 0.36.x service and a 0.36.3 window work together.

### Fixed

- The process inspector's memory map named no heap, stack, PEB or TEB of
  a process that was still starting, and said the process refused to be
  read: such a process has no heap list yet. Everything else is named
  now and the default heap is left out until it exists.
- German wrote some percentages with a space ("100 %") and most without;
  all are written "100%" now.
- Disks groups the file and folder counts of a scan ("1 204 311 files").
- The process inspector's CPU row shows one decimal, as its header and
  the process table do.

## [0.36.2] - 2026-11-18

[Release scope and validation](docs/0.36.2-review.md)

Fixes from the visual review of the pages 0.36.x had not looked at
(Processes, Disks, Sensors, Governor, Limits, Kill list, Network, Ports,
Startup and the rest) in English, Turkish and German. IPC stays at
protocol 18, so a 0.36.x service and a 0.36.2 window work together.

### Fixed

- The process inspector wrote its up time as "2h 00m 03s" in every
  language; it uses the window's units now ("2 sa", "2 Std."). Lengths of
  two days or more are written in days and hours ("6 gün 23 sa",
  "6 Tage 23 Std.") instead of hours alone.
- Sensors' *Min / max* column used a decimal point in Turkish and German
  while the reading beside it used a comma.
- English: the Governor's effective limits and its events named the
  priority class as Windows' API does ("BelowNormal"); they say "below
  normal".
- Limits wrote memory budgets in "GB" though they are GiB, as the rest of
  the window and the service count them; `wtm config` lists them in GiB
  too.
- Kill list: the CPU field put the percent sign after the number in
  Turkish ("50% CPU"); it reads "%50 CPU" like the rest of the window.
- Network wrote protocols as "Tcp" and "Udp"; they read "TCP" and "UDP".
- A count of one took the plural in German, French, Spanish, Italian,
  Dutch, Brazilian Portuguese and Ukrainian ("1 TCP-Ports lauschen",
  "1 Autostart-Apps").
- Turkish: a percentage no longer takes a suffix that only fits some
  numbers ("%50'ı"); "instance" is "kopya", not "örnek"; the Limits
  dry-run notice, *Ask AI about this PC*, the uninstall notice, the fan's
  manual duty and "stays above … for …" read naturally.
- German: "Zuwachs/Std." and the GPU card's busiest-engine line.

## [0.36.1] - 2026-11-18

[Release scope and validation](docs/0.36.1-review.md)

Lengths of time and period buttons are written in the window's language,
found by the visual review of 0.36.0's new pages in English, Turkish and
German. IPC stays at protocol 18, so a 0.36.0 service and a 0.36.1 window
work together.

### Fixed

- Lengths of time are written in the window's language: container alerts,
  a container's and a device's recorded history, App history and the
  watch notices said "1m 15s" and "21h 00m" in every language; Turkish
  now reads "1 dk 15 sn" and "21 sa", German "1 Min. 15 s". The 1 h,
  6 h and 24 h period buttons of App history, recorded incidents and a
  device's recorded history are translated too ("24 sa", "24 Std."), and
  a sentence ending in an abbreviation no longer gets two full stops.
- Turkish: the support bundle's opening sentence read awkwardly; it now
  says the text below is saved as shown.

## [0.36.0] - 2026-11-18

[Release scope and validation](docs/0.36.0-review.md)

The service keeps a week of per-minute history for each disk, network
adapter and GPU, containers keep their last 24 hours and can raise CPU and
memory alerts, About exports a support bundle, the Overview can be
arranged and is redrawn, and the updater holds an update to the publisher
of the build that runs it. IPC moves to protocol 18 (a device's history can
be asked for): update the GUI, CLI and service together; a window and
service of different protocols refuse each other, as before.

### Added

- About has *Export support bundle…*: one text file to send with a
  problem report, with this window's diagnostics, the service's status
  (counts and switches, never names), the last 100 warnings and errors and
  the last 200 warning and error lines of the service log. The whole text
  is shown first, and what is saved is what was shown, through the
  Windows Save As dialog. Secrets (Bearer tokens, `key=`/`token=` URL
  values, a Telegram bot token in a URL) and the account name and profile
  folder are always hidden; process names (every `.exe` name, and the
  names this window knows), paths (spaces included) and a kill-list
  entry's command-line text are replaced unless *Include process names
  and paths* is ticked. config.toml, telegram.toml, ai.toml, environment
  variables, window titles and container logs are never read for it,
  nor are processes' command lines, and nothing is uploaded.
- *Customize Overview…* (at the end of the Overview, and in Settings →
  Appearance) hides any of the five resource cards and the Docker,
  protection, busiest apps, recent actions and hardware sections, and
  moves them up or down within their group, from the mouse or the
  keyboard. Changes apply on *Apply*, *Restore default layout* brings
  every card back in its first order, and the choice is remembered.
  Warnings (programs not responding, swarms, the verdict, the rescue core
  and game mode) always show. A card added by a later version shows until
  it is hidden, and a card this version does not know is dropped without
  resetting the other window preferences.
- Container alerts (Settings → This window, off by default): a Windows
  notification when a running container stays above a CPU or memory limit
  for the chosen time, another when it is back below, and one when it
  stops or is removed while over a limit; the Containers page lists the last
  50. CPU is compared as a share of the CPUs the container can use, so
  Docker's Linux count (100% per core) and Windows count give the same
  meaning, and the notice shows Docker's own figure too. Containers are
  followed by name across restarts and re-creation. Late measurements,
  Docker being unreachable, a cut listing or another context never raise or
  end an alert, and an ended alert stays quiet for five minutes. While on,
  Docker is read every 10 s in the background, without details or logs.
- A container's details show its last 24 hours, a minute at a time: CPU
  and memory averages with peaks, gaps where Docker was not read, and how
  much of the day was recorded. It is kept by Docker context and name, so a
  restarted or re-created container goes on with its line, and saved to
  `%LOCALAPPDATA%\RustWTM\container-history.json` (names and figures only;
  at most 64 containers; *Clear history* forgets it). It fills while
  Containers or Overview is open, or while container alerts are on.
- Events (and recorded incidents) show when sensor reading fails and
  resumes, and when a controlled fan goes back to hardware automatic because
  its temperature is missing or stale, fails, or comes back under software
  control. Only changes that last three readings (about six seconds) are
  logged, and only while the sensor helper runs.
- Events lists container alerts too, and every event has a source (the
  service, this window or Docker) that can be filtered on. An event's
  details say where it was recorded, how exact its time is and how long it
  is kept, and lead to the process it names (only while the same PID and
  name run), to Containers or to Sensors & cooling. The Performance charts'
  event markers include container alerts as well.
- Disk, network and other transfer-rate graphs no longer drop their scale
  the moment a burst scrolls out of view: while following live, the scale
  grows at once and shrinks only after the lower step has been enough for
  ten seconds. An inspected range is still scaled to fit exactly.
- The service keeps a week of per-minute history for each disk, network
  adapter and GPU in `history.sqlite`: the average and peak of a disk's
  active time, read and write rates, an adapter's receive and send rates,
  and a GPU's load and memory in use. Devices keep their history across
  restarts: disks by model, GPUs by name (each with an ordinal among equal
  ones), adapters by the ID Windows keeps for them. A device whose model or
  name cannot be read is not recorded. At most 32 devices are recorded,
  which bounds a full week to about 22 MB. A device's Performance page shows
  it under *Recorded history*, for the last hour, 24 hours or 7 days: the
  average and the peak of each measure, minutes not recorded left empty,
  and how much of the period was recorded.
- The updater holds an update to the publisher of the RustWTM that runs it:
  a signed build installs only an MSI with a valid embedded signature whose
  certificate names the same validated publisher (name, organization,
  place and country), checked before Windows asks for administrator rights
  and again on the copy only administrators can reach. Every release so far
  is unsigned, so for now updates still rely on the release's SHA-256;
  pinning starts with the first signed build installed.
- After an update RustWTM says what became of it, in the status bar and in
  Events: installed, installed with a restart of Windows needed, canceled
  at the administrator prompt or in the installer, stopped because the
  installer changed or had another publisher, or the installer's error code.
  Before, a declined prompt or a failed installer just started the old
  version again without a word.

### Changed

- The Overview is redrawn. Each resource card is tinted in its colour and
  shows what its reading is made of: a cell per logical processor, the
  in use, modified, standby and free memory, the busiest GPU engines, how
  busy each disk is and how full each network link is (hover for the
  numbers). The verdict leads the page with the process, thread and
  handle counts and the hottest sensor beside it; the rescue core, game
  mode and programs not responding are marked notices. The busiest apps
  and Docker containers have bars ranking them, the protection state is a
  pill with its facts as chips, the levels are one segmented control, and
  recent automatic actions are a timeline coloured by level. Nothing
  animates, so the page asks for no extra redraws.

### Fixed

- The service kept every daily log file for ever (30 files, 33 MB after a
  month on one PC); it keeps the last 14 and removes older ones when it
  starts and each new day. A log folder that cannot be opened no longer
  stops the service from starting; it then runs without its file log.
- *Copy diagnostic information* wrote the interface scale with the
  window's percent style ("%125" in Turkish) in an otherwise English
  report; it says "125%".

## [0.35.0] - 2026-11-16

[Release scope and validation](docs/0.35.0-review.md)

A review release: every page was gone over visually and functionally.
Settings no longer rewrites config.toml when it is only opened, a save
made from an older text is refused instead of undoing the other change,
and numbers use the language's decimal sign. IPC stays at protocol 17,
so the GUI and the service of 0.34.0 and 0.35.0 work together.

### Changed

- Every page was reviewed visually in English and Turkish, light and
  dark, wide and compact; what follows came out of it.
- Table cells centre their content in the row, so names, plain labels and
  numbers line up; the Disks folder tree indents across, with every row
  keeping the expander's slot.
- Dialogs have room around their content; About's Check for updates
  button is centred.
- A disabled primary action (Save, Add entry) is an ordinary disabled
  button instead of faded orange, and Panic is red only when it can be
  pressed.
- More below is a rounded pill; in a short window the navigation rail
  keeps the current page in view; a truncated label shows one tooltip,
  not two.
- On a narrow window the Performance timeline shows the time of day, with
  the full date in its tooltip, so its actions stay on one row, German
  included. Overview's Disk card is "Disk & I/O", like the page it opens.
- Kill list and Limits rows use pencil and bin icons for Edit and Remove;
  the AI key field lines up with the fields above it.
- Ports gives spare width to the tool names; App history keeps room for
  its findings; the process inspector's Refresh is an icon; Telegram's
  fields line up; Events messages start under their header and every
  search field says what it searches.
- Turkish: process is "işlem" and service "servis" throughout,
  percentages are written %42 (sliders too), seconds are "sn", and the
  kill list, port categories, AI effort levels and disk read and write
  labels are translated.
- Numbers use the language's decimal sign: Turkish, German, French,
  Spanish, Italian, Dutch, Polish, Portuguese, Russian, Ukrainian,
  Indonesian and Vietnamese write 12,5 and 8,0 GiB. Number fields show
  the comma and accept either sign when typed. Copied diagnostics, logs,
  config.toml and the service keep the point.
- English counts of one read in the singular ("1 startup app",
  "1 TCP port listening").
- On a narrow window, Ports' developer tools table drops the Kind column
  and cuts long tool and program names (shown whole on hover), so Open,
  End and Show stay in view instead of behind a sideways scroll.

### Fixed

- Opening Settings › Service settings could change config.toml without
  any input: number fields pulled hand-set values into their range
  (history_days 730 became 365) and sliders rounded them. Shown values
  are now left alone until the user changes them, and the governor's two
  thresholds can no longer cross and lock the form. Kill list, Limits
  and the rule editor do the same: editing a 2-core limit before the
  first sample no longer saves it as 1 core.
- Clicking a Find handle or DLL hit never loaded the process's details.
- A wait-chain analysis that could not run read "0 threads, 0 blocked";
  it now says it is busy, or that its counts are partial.
- Go to services could open an empty list when Stopped was chosen
  earlier; Details and Properties bring back a hidden inspector.
- A kill-list entry without automatic ending could be added twice, and
  an invalid config.toml showed as an empty kill list.
- Renaming a limit onto another app's limit overwrote it; a refused rule
  save lost the rule being edited.
- Ports' Address column sorted by memory; Overview's Copy Current copied
  nothing for CPU, Memory and GPU.
- Recorded incidents and App history could show another period's data,
  or keep loading for ever; Analyze on a second drive during a scan was
  dropped.
- Network's empty state could not clear a kind filter; About pointed at
  an update bar that Later had hidden; AI's Forget key saved other
  unsaved edits.
- A config save built from an older text (two quick removals in the
  kill list, or an edit made to the file meanwhile) undid the other
  change; it is now refused with a message and the page reloads.
- The tray's Notifications choice is remembered; Restart Windows
  Explorer is offered only on the Explorer showing this desktop, the one
  it restarts.
- Changing tray start while administrator startup was set in a window
  that is not elevated restarted the window and dropped the change.
- The CPU frequency and fan-control confirmations check again before
  applying, in case the service, rights or readings changed meanwhile.
- An update already found stays offered when a later check fails
  offline. Removing an entry from a config.toml that writes the kill
  list, limits or rules as an inline array now says it cannot, instead
  of reporting a removal that did not happen.
- The Network tab reads RustWTM's firewall rules again each minute and
  shows a read error; the Disks tab no longer polls disk activity during
  an analysis or on File owners.
- Inspector filters (Handles, Windows, Memory map) are kept per process
  and say when nothing matches; Containers sort CPU and memory by what
  they show, and "Stopped" is "Not running".
- Sensors' Reset min/max no longer adds the current sample twice; the
  welcome guide's "Continue to overview" goes to the overview; Overview
  offers "Restart as administrator" only to a window that is not
  elevated; "Show hidden devices" counts only devices present.
- Limits could show usage as "-0.00 cores".
- Largest files showed nothing for an unknown modification time, which
  put Show under Modified; it shows a dash.
- A disk's NVMe temperature tile and graph read "42.0 C"; they say
  "42.0 °C", as its Details page does.

## [0.34.0] - 2026-11-15

[Release scope and validation](docs/0.34.0-review.md)

More of Process Explorer and System Informer: a system-wide Find handle or
DLL, Find Window's Process, a Windows list, heaps and stacks named in the
memory map, and I/O, network and GPU graphs in the process inspector; and
Hardware specifications becomes a spec sheet. IPC stays at protocol 17,
so the GUI and the service of 0.33.0 and 0.34.0 work together.

### Added

- Processes has Process Explorer's Find handle or DLL, the magnifier at the
  end of its toolbar: every process with a file, registry key or other
  object open, or a DLL loaded, whose name contains the text (three
  characters or more). Processes are searched one
  at a time with this window's own rights and the Handles view's limits,
  and hits arrive as each is done; Stop ends the search, and it stops by
  itself at 1,000 hits or after a minute. The window says how many
  processes could not be opened and in how many names were not all read,
  so that no hits never claims more than was searched. Clicking a hit shows
  the process in the inspector, unless it has exited since. lsass.exe and
  lsaiso.exe are never opened.
- The Memory map names what a process keeps in its private memory: its
  heaps (the default one marked), each thread's stack and TEB, and its PEB,
  with the 32-bit copies of a 32-bit process marked as such, and totals the
  memory of its heaps and stacks. Stacks and TEBs come from the threads'
  own records and the default heap from the PEB; other heaps, which the
  PEB does not list completely on every Windows build, are known by the
  signature in their header. Only those pointers and signatures are read,
  never other memory, and only from processes that allow reading their
  memory; the others still get the full map, with a note that these names
  are missing. Large blocks a heap allocates on their own are not named.
- The process inspector has System Informer's Windows list: the process's
  top-level windows on this desktop with their title and class, visible
  ones first, hidden ones on request, and "Not responding" on a visible
  window that has stopped answering. Switch to restores a minimized window
  and brings it to the front without keeping it on top, and says when
  Windows keeps the focus elsewhere or the window has closed. Each window
  must belong to one of the process's threads, so a newer process with the
  same PID never inherits the list, and nothing is sent to the windows
  while they are listed, so a hung one cannot stall it. Titles often name
  documents, mails or web pages: they are shown, never logged.
- The process inspector graphs its reads and writes (all its I/O, as in
  its Disk read and Disk write rows), network traffic and GPU use over the
  last two minutes beside CPU and memory, as System Informer does. Each
  appears once the process has used it in that time, so an idle process
  keeps a short panel. The graphs share one axis width,
  so their time axes line up, and their scales step in round numbers
  ("20%", "4.0 MiB/s", "1.0 GiB") so each keeps a labelled mark.
- Processes has Process Explorer's Find Window's Process: drag the
  crosshair at the end of the toolbar onto any window and release, and the
  process that owns it is selected and shown in the inspector, with the
  search and filters cleared so its row is in view. The innermost window
  under the pointer counts. Released over RustWTM itself it does nothing;
  over the bare desktop, or over a process not listed yet, it says so.

### Changed

- Hardware specifications is a spec sheet instead of a list of tables: a
  banner with the PC's name and its cores, threads, memory, storage and
  graphics in large type, then an illustrated card per part: the processor
  with a map of its cores and threads, its clock and its caches; memory as
  one drawn stick per slot with its size; drives scaled by capacity with
  their interface and firmware; graphics adapters with their driver; and
  the board with its BIOS. Every field is still under "All details" for
  copying, and parts Windows does not describe are left out rather than
  drawn empty.

## [0.33.0] - 2026-11-15

[Release scope and validation](docs/0.33.0-review.md)

The process inspector gains Process Explorer's and System Informer's
process views: Security (the token's groups and privileges), Environment,
Handles and a Memory map. Each is read on request, with this window's own
rights only and never through the service; Environment, Handles and Memory
map refuse lsass.exe and lsaiso.exe. IPC stays at protocol 17, so the GUI
and the service of 0.32.0 and 0.33.0 work together.

### Added

- The process inspector's Security button lists what the process's token
  holds, as Process Explorer's Security tab does: the account's SID (with a
  copy button), the session, whether it runs in an app container, each group
  with how the token uses it (deny only, disabled, integrity, logon session,
  owner, domain-local, mandatory) and each privilege with whether it is
  enabled and Windows' own description on hover. It is read once on request,
  by this window with its own rights, and Hide puts it away.
- The process inspector's Environment button lists the process's environment
  variables by name, as Process Explorer's Environment tab does, with long
  values whole on hover, a copy menu on each value and Copy all; 32-bit
  processes are read from their own block. It is read once on request, by
  this window with its own rights and never through the service, and is
  only shown, never logged or saved, since variables often hold secrets;
  Hide lets go of them. As with memory dumps, lsass.exe and lsaiso.exe are
  refused.
- The process inspector's Handles button lists the files, registry keys and
  other objects the process has open, as Process Explorer's handle view does:
  the type, value (with the granted access on hover) and name, with files as
  drive paths, keys as HKLM or HKU paths and processes and threads by name
  and ID. Named handles are shown unless unnamed ones are asked for (all of
  them when names cannot be read), a filter matches types and names, and the
  most common types are counted. Names need the right to copy the process's
  handles; each is copied with no access, its type confirmed on the copy,
  named and closed at once. Only disk files are named, on a helper thread
  given half a second per file, since naming a pipe can block. At most
  200,000 handles are listed and 5,000 named per read; lsass.exe and
  lsaiso.exe are refused. It is read on request, by this window with its
  own rights.
- The process inspector's Memory map button shows the process's address
  space as VMMap does: committed and reserved bytes of images, mapped files,
  shareable and private memory, then each allocation, most committed first,
  with its address, protection and file (the full path on hover). Private
  memory that has become executable is marked "+X" and summed, with a note
  that JIT compilers make it as well as injected code. Only the layout is
  read, never the memory, with limited query rights; at most 200,000 regions
  are walked within three seconds and the map says when it stopped early.
  lsass.exe and lsaiso.exe are refused.

## [0.32.0] - 2026-11-14

[Release scope and validation](docs/0.32.0-review.md)

Performance reaches Windows Task Manager parity: every disk, network adapter
and GPU has its own page and graphs, and each page lists what Task Manager
lists under its graph. Processes gains Task Manager's Details columns and a
Threads view, and the system tabs gain Startup impact, publishers, service
groups and Send message. IPC moves to protocol 17 (the sample carries each
adapter's traffic, each GPU's load and memory and more per-process figures);
the GUI and the service must be updated together.

### Added

- Performance lists each physical disk ("Disk 0 (C:)"), each network adapter
  ("Wi-Fi", "Ethernet") and each GPU ("GPU 0") in the rail and the compact
  chip row, each with its own sparkline. The selected device is remembered by
  its model and position rather than by the identifier Windows assigns at
  each start, so it is still selected after a restart; a device that goes
  away falls back to the next one of its kind or to the combined view.
- Disk pages graph active time and the read/write transfer rate, and list the
  active time, average response time, read and write speed and queue length,
  then the model, SSD/HDD and bus, capacity, formatted size, system disk, page
  file and each volume's free space. While the page of an internal SSD is
  open it also shows the drive's temperature with its warning and critical
  limits and, for NVMe drives, the remaining endurance, available spare,
  power-on hours, data read and written, unsafe shutdowns and media errors.
  Hard disks and USB drives show none, since asking could spin them up.
- Network adapter pages graph the adapter's own receive and send traffic and
  list it in bytes and bits per second, the link utilization, adapter name,
  connection type, link speed, MAC address, IPv4 and IPv6 addresses and DNS
  suffix; Wi-Fi
  adds the network name, signal strength and radio standard, read only while
  its page is open because Windows 11 24H2 ties them to location access.
- GPU pages graph the GPU's utilization, four engine graphs (3D, Copy, Video
  Encode, Video Decode first, as Task Manager), and dedicated and shared memory
  against the card's capacity, and list the memory figures, temperature, fan
  speed and memory clock, model, driver version and date and DirectX feature
  level, with the engine search. The rail shows each GPU's temperature with
  its load ("38% (46 °C)"), as Task Manager does.
- The CPU page lists the utilization, current speed, processes, threads,
  handles and up time, the kernel, DPC and interrupt time, interrupts, context
  switches and system calls per second and the processor queue, then the
  model, base speed, sockets, cores, logical processors, virtualization and
  L1/L2/L3 cache sizes.
- The Memory page adds compressed memory and, from the firmware's SMBIOS
  table, the memory speed, slots used, form factor, memory type and each
  module.
- Every device page has a "Copy details" button, as Task Manager's Copy. The
  All resources summary shows the up time.
- Processes offers Task Manager's CPU time and Status (Running, Suspended,
  Not responding) columns, and Disk read and Disk write, the two halves of
  the Disk column (like it, all of a process's I/O); the CPU, I/O and
  Diagnostics column profiles include them.
- Processes also offers Peak working set, Paged pool, Non-paged pool, Page
  faults and Page faults/s (from the same kernel snapshot as the other memory
  columns; the Memory profile includes them), and GPU engine ("GPU 0 - 3D",
  numbered as on the Performance page, shown while the process uses it) and
  Shared GPU memory.
- Realtime priority is offered, after a warning, as in Task Manager. Without
  administrator rights Windows quietly applies High instead; RustWTM reads
  the priority back and reports that.
- Users: "Send message…" in a session's menu shows a message on that user's
  screen, as Task Manager's Send message, without waiting for an answer.
- Processes offers GDI objects and USER objects. They are read only while one
  of those columns is shown, opening each process for a moment with query
  rights; processes this window cannot open show "—", and app rows show the
  sum of what was read.
- Services shows each service's host group (Task Manager's Group column, the
  `svchost -k` group), searchable and sortable.
- App history lists the network bytes each app received and sent in the
  window (Task Manager's Network column; the total, with received and sent on
  hover). The history database gains two columns, added to older databases
  when the service opens them; minutes recorded before have none.
- Settings has "Default start page": the window opens on the chosen page, or
  on the last page used, as before.
- Startup apps shows Task Manager's Startup impact: High, Medium or Low by
  Microsoft's limits (more than 1 s of CPU or 3 MB of disk is High; 300 ms or
  300 KB is Medium), with the CPU and disk figures on hover, or "Not
  measured". The figures are those Windows records for the account at its
  last sign-in (`WDI\LogFiles\StartupInfo`), with the processes a program
  started counted toward it. Only administrators may read them, so the
  service reads them for the connected account (taken from the connection,
  never from the request, so nobody sees another account's) and an elevated
  window reads them itself; otherwise the column shows "—". Command lines in
  those reports are never read out. Startup-folder shortcuts are not matched
  and show "Not measured".
- Set affinity: the process details choose the processors a process may run
  on, out of those of its processor group, as Task Manager's dialog.
- "Go to services" in a process's menu opens Services with the services that
  process hosts; the Services search also finds a service by its process ID,
  and "Open Services" opens the Windows Services console.
- Startup apps lists each program's publisher (the company in its version
  resource), searchable and sortable. It is read once per command and only
  for programs on local fixed drives, never mapped network, removable or
  optical drives; a program on a sleeping hard disk may still wake it once.
- Settings has "Always on top", which keeps the window above other windows
  and comes back after an alert or the tray brings the window forward.
- Performance: right-clicking a disk, adapter, GPU or the battery in the rail
  hides it or moves it up or down; "Show hidden devices" under the rail brings
  hidden ones back. CPU, Memory and the combined views always stay listed. The
  choice is kept across restarts.
- Each GPU engine graph has a menu to choose the engine it shows, as in Task
  Manager; the choice is kept per GPU, and an engine the GPU does not have
  falls back to Task Manager's choice.
- The CPU page lists the current speed of each logical processor, read with
  the same counter as the overall speed.
- "Summary view" under the rail (or double-clicking a resource) shows only
  the resource list, as Task Manager's summary view; choosing a resource or
  "Show details" returns to its page.
- Network adapter pages list the five processes with the most network
  traffic now, and the combined Disk & I/O page the five with the most I/O.
  Windows does not record which adapter or disk a process used, so the
  lists cover all adapters, or all devices (the I/O counters also count
  network and pipe I/O), and say so; per-process network needs the service
  or administrator rights.
- A Battery page, a RustWTM addition, on PCs with a battery: the charge over
  time, power source, charging, time left and battery saver. Capacity and wear
  stay on the Devices page.
- Processes offers more of Task Manager's Details columns: Cycle (the share
  of all processor cycles, idle included), Memory (shared working set), I/O
  reads, I/O writes, I/O other and their bytes (totals since the process
  started, of every kind of I/O), Description, Publisher, UAC
  virtualization (Not allowed, Disabled, Enabled), Data execution prevention
  and Hardware-enforced Stack Protection (Compatible modules only, All
  modules, or either in audit mode), Working set delta (memory) and PF
  Delta (changes since the previous sample), I/O priority (Background, Low,
  Normal, High, Critical) and Package name (for packaged apps), plus an
  Efficiency mode column (On, Off, Windows decides), which Task Manager
  shows only as a status. The security columns and the package
  name are read once per process with the other process facts; I/O
  priority and efficiency mode can change and, like GDI and USER objects,
  are read only while their column is shown. Processes this window may not
  query show "—", and app rows show a value only when every process shares
  it. The CPU, Memory, I/O and Diagnostics profiles include the new columns
  that fit them, and the column menu gains Program and Security groups so
  that no group outgrows a small window.
- "Threads" in a process's details lists its threads, as Process Explorer's
  and System Informer's Threads tab: each thread's CPU since the last read
  (counted like the process CPU column), start address as module+offset,
  state (with the wait reason on hover), current and base priority, and
  context switches. It is read again each second only while it is shown,
  busiest first, at most 50 rows. A thread's start address is read once,
  when it first appears, and needs rights to query the thread; otherwise it
  shows "—". The view is read-only.

### Changed

- The combined Disk & I/O page explains that it graphs the I/O of all
  processes and that each disk has its own page. Combined network and GPU
  views appear only when Windows reports no single adapter.
- IPC protocol 17: `SystemStats` gains `net_adapters` and `gpus`, each disk
  its average response time and queue length, and each process `memory`
  (peak working set, pools, page faults, and the working set and page-fault
  changes since the last sample) and `gpu_detail` (shared GPU memory,
  busiest engine as `{ "luid", "kind" }`), `io` (I/O operations and bytes
  since start) and `cycle_percent`. `wtm list --json` includes them in each
  process. App history rows and summaries gain `net`
  (bytes received and sent), and the new `StartupImpact` request returns the
  connected account's startup usage per program.

### Fixed

- Right-clicking a user session's text now opens its menu; before, only the
  empty parts of the row did.

## [0.31.0] - 2026-11-13

[Release scope and validation](docs/0.31.0-review.md)

A visual redesign after the Windows 11 (Fluent) look. No setting, default or
policy changes; IPC remains protocol 16.

### Changed

- Controls and surfaces are rounded (4 and 8 points); the square geometry
  rule is retired. Selected segmented choices are raised chips with a short
  accent underline, and flyouts have soft shadows.
- Every settings page lists one option per row: a Windows icon, the title, an
  optional description and the control at the right edge. On/off options are
  switches showing their state. Service policies use one column with a
  heading per policy; Telegram and AI assistant settings follow the same rows.
- Tables draw no row or column lines by default; both can be switched on under
  Settings → Process workspace. The process table has no outline.
- Charts draw no axes or tick labels: a tinted outline and grid, the top of the
  scale above and the visible time span below. Rate scales move in 1-2-5 steps.
- Performance lists the resources in a rail with their latest reading and a
  one-minute sparkline when the window is wide, and the timeline toolbar is one
  row with icon buttons for sample, zoom and live actions.
- The Processes resource cards form one continuous band; inspector tiles and
  Overview cards are rounded. The Limits and Kill list forms use option rows.
  Plot grids are faint.

### Fixed

- An option's title sits level with its control, and text fields in rows with
  a description keep their full width.

## [0.30.4] - 2026-11-13

0.30.3 was tagged but never published: its build stopped at a test that
depended on the build server's desktop. 0.30.4 contains everything listed
under 0.30.3 and 0.30.2.

### Changed

- The release and CI test steps stop after 30 minutes instead of holding a
  build for hours when a test hangs.
- The Run new task tests no longer ask the real desktop shell; every outcome
  of the Explorer request is exercised directly.

## [0.30.3] - 2026-11-13

0.30.2 was tagged but never published: its build stopped in the test step.
0.30.3 contains everything listed under 0.30.2, plus this fix.

### Fixed

- Run new task from a window running as administrator no longer waits
  without end when Windows Explorer does not answer: after five seconds it
  reports that Explorer did not answer instead of starting the program twice.
  The proof that asks the real desktop shell is skipped on build servers,
  which have no interactive desktop.

## [0.30.2] - 2026-11-13

[Release scope and validation](docs/0.30.2-review.md)

### Added

- About shows what changed in the running version, read from the changelog
  built into the program. Groups expand and collapse one by one or all at once.
  Entries are in English.
- Devices and health: hide devices from the list or move them up and down from
  a device's context menu. *Shown devices* brings hidden ones back. Disks can
  follow their Windows disk number or a custom order. The choice is remembered.
  Devices are moved with menu actions, not by dragging. A GPU is remembered by
  its adapter LUID, which can change after a restart.
- CPU performance: each logical processor's graph also shows kernel time as a
  darker line. *Show kernel time* turns it off. This window measures it itself,
  so the service and its protocol are unchanged.
- GPU devices show the driver version, the driver date and the highest
  Direct3D 12 feature level. These are read from the registry, so no Direct3D
  device is created and no graphics driver is loaded into RustWTM.
- SATA/ATA disks show SMART readings: reallocated, pending and offline
  uncorrectable sectors, remaining life, power-on hours, start/stop and power
  cycle counts, and total host reads and writes in vendor units. The temperature
  also comes from SMART when Windows does not report one. Windows grants these
  readings to administrators only. They are read at most every ten minutes and
  never on PCs with a RAID controller. USB and NVMe disks are not queried.
  Not yet validated on real SATA hardware.
- *Yield memory when hidden* (Settings, off by default): after the window stays
  minimized or in the tray for the chosen minutes, RustWTM lowers its own memory
  priority, so Windows reclaims its memory before other programs' memory.
  Nothing is freed at that moment, and the priority returns to normal when the
  window is shown.
- Hold Ctrl to freeze the process list and the performance charts for a quick
  look; letting go follows live data again. Pressing *Pause updates* while Ctrl
  is held keeps the list Ctrl froze.
- Process list keys: Enter shows the details (a hidden inspector comes back),
  Alt+E or Delete asks to end the selected process, Shift+Delete ends it without
  asking, and Page Up/Down, Home and End move the selection. Typing a letter or
  digit on the list starts a search with it; `/` moves to the search.
- Lists sort names the way people read them: "app2" before "app10", and
  capitals and accents no longer split names apart.
- Service host processes name the services they run after their name
  ("Services: DCOM Server, Remote Procedure Call and 3 more"), the details list
  them all, and searching for a service name finds its host.
- New process columns: Parent PID, Image path, Start time and Integrity (Low,
  Medium, High, System…). The details panel shows the integrity level too.
- Network connections: All, Listening, Established and UDP filters (remembered).
  A number in the search is an exact port or PID, so 80 no longer lists 8080.
  Rows without an owner read *No owning process*, rows whose program ended read
  *Exited*, and double-clicking a row shows its program in Processes.
- Memory performance: a bar of in-use, modified, standby and free memory, plus
  paged and non-paged pool, cached and hardware-reserved memory. This window
  reads them itself without administrator rights; parts Windows does not report
  are left out, not estimated.
- *Restart Windows Explorer* on an explorer.exe row, after a confirmation. The
  new Explorer is created under the old one, so it keeps the same account and
  rights even when RustWTM runs as administrator; a stuck Explorer is ended
  after six seconds, and a desktop Windows brings back by itself is kept.
- Run new task without *as administrator* now starts the program with the
  user's standard rights even when RustWTM runs elevated, through the desktop's
  Explorer, as the Run dialog does. Without a desktop it starts as before.
- *Open Windows Task Manager once* in the Task Manager replacement settings
  starts the real Task Manager past the redirect; Ctrl+Shift+Esc still opens
  RustWTM. Without administrator rights it asks through UAC first.
- Pins and notes on Services, Startup apps and Network connections: right-click
  a row to keep it at the top or write a note beside it. Searches include notes.
  Connections are remembered by program and port, not by PID.
- About → *Copy diagnostic information* copies the version, Windows build,
  rights, engine, language and display settings for a problem report. Process
  names, command lines, account and computer names, paths and addresses are
  never included.
- Folder owners also lists programs working inside the folder (a console
  sitting in it, for example), which keep it from being removed or renamed.
  32-bit programs and processes this window may not read are not checked.

### Fixed

- A slow disk performance-counter query no longer removes every disk from
  Devices and health. The disks are still listed, and the timeout appears as a
  warning.

## [0.30.1] - 2026-11-12

[Release scope and validation](docs/0.30.1-review.md)

### Added

- AI assistant with your own API key. Right-click a process → *Diagnostics* →
  *Ask AI about it*, or *Ask AI about this PC* in the system overview: RustWTM
  gathers the facts (usage, path, command line, signature, parent and child
  processes, hosted services, ports, startup entries, 24-hour history) and a
  model explains what the process is, whether it looks legitimate, whether it
  is safe to end, and what slows the PC down. Providers: Anthropic (Claude,
  native Messages API), OpenAI, Google Gemini, OpenRouter, Groq, DeepSeek,
  Mistral, xAI, and local models through Ollama, LM Studio or any
  OpenAI-compatible server. Set up in *Settings → AI* (with *List models* and
  *Test connection*) or with `wtm ai setup`, `wtm ai key`, `wtm ai explain`,
  `wtm ai advise`; `--dry-run` prints what would be sent.
- Privacy and safety: off until you agree; API keys are sealed with DPAPI for
  your Windows account; secrets in command lines (passwords, tokens, keys,
  URL credentials) and your account name are masked before sending, command
  lines can be left out entirely, and *Show what was sent* displays the exact
  text. Facts are fenced as data so program-chosen names cannot instruct the
  model, and the model only advises: it is never given control. Keys travel
  only over HTTPS or to this PC, and redirects are never followed with a key.
- The assistant can look things up: when the facts it was given do not settle a
  question, the model may call RustWTM's read-only tools (another process, its
  tree or modules, services, startup programs, connections, history). Bounded
  to six rounds and five minutes, every result masked and fenced like the
  facts, control tools refused, and *Stop* ends it. Models without tool
  support answer from the facts. Turn it off in *Settings → AI assistant* or
  with `wtm ai setup --lookups off`. Ready-made questions (what slows this PC
  down, startup programs to disable, is it safe to end, could it be malware)
  and *Ask AI about it* in the selected process's details.
- MCP server: new read-only tools `process_report`, `process_tree`,
  `process_modules`, `services`, `startup_items` and `app_history`, and the
  prompts `explain_process`, `diagnose_slowdown` and `security_review`.
- Processes: new optional User name, Architecture (x86/x64/ARM64), Elevated and
  File version columns. The Diagnostics column profile includes them. Values
  that this window's rights cannot read show as "—", never as "No".
- Hide system processes: a toolbar switch hides Windows components and services
  (core processes, session-0 programs from the Windows folder,
  System32/SysWOW64/SystemApps helpers). Settings → Processes has editable
  "Always show" and "Also hide" program lists. The selected process always
  stays visible.
- Process tree: nodes can be collapsed and expanded individually. The column
  header menu has Expand all / Collapse all, and there is a "Start the process
  tree collapsed" option.
- Group processes by user: Settings → Processes offers Automatic / Always group
  / Never group for the List view. Automatic groups only while more than one
  person runs programs. A group's context menu offers Manage user accounts and
  "Sign out…", which uses the existing sign-off confirmation.

### Changed

- Verify and reuse complete published website image packages on repeated backfills,
  preserving their bytes when measured frame timings differ in a fresh render.
- Build a versioned website image package from the exact release's fixture-rendered
  interface, and publish it with the installers so homepage highlights and the
  screenshot gallery can follow new stable releases automatically.
- Refresh the product website after successful release publication, release-note
  edits and changelog changes through a repository-scoped GitHub App connection.
- The CPU overload alert closes by itself 15 seconds after the load is back to
  normal, with a visible countdown; *Keep it open* stops it.
- Suspending a process, or every process of an app, now asks for confirmation
  first and explains that its windows stop responding until it is resumed.
  Core Windows processes and RustWTM itself stay protected as before.

## [0.30.0] - 2026-11-11

[Release scope and validation](docs/0.30.0-review.md)

### Added

- A skippable five-step quick setup opens on first use and once after each
  version change. Review language, appearance, process layout, tray readouts
  and refresh/update preferences before applying. Existing choices are preserved;
  reopen the setup from Settings at any time. The final review groups choices
  into compact sections with expandable details and direct editing; edited
  sections return to the review without committing the draft.
- Startup apps support case-insensitive name, command, scope and source search,
  combined with enabled/disabled filters, Ctrl+F, Escape and filter reset.
- Choose row and column separators independently across tables. Processes can
  show the Windows file description with the executable name in muted text.
  Name sorting follows the selected presentation and search accepts either name.
- Right-click process headers for sort direction, grouped column visibility,
  fitting widths, column layouts and display options. Data views expose copy,
  navigation and applicable item actions through context menus.
- Process actions group resource limits and diagnostics into compact submenus.
  Disk activity menus copy file paths and readings, and open the selected owner
  in Processes. Process and port menus share viewport-bounded scrolling.

### Fixed

- Overview survives zero-width native startup and measurement passes. Resource
  cards fall back to one column before gutters can produce a negative width.
  Page layout waits for a nonempty client area while visibility and close
  handling remain active. Regression coverage includes every page and recovery
  to a normal window size.
- Restored native window geometry respects the 820×500 minimum, including stale
  64×64 saved windows. Valid sizes, position, maximization and visibility are
  preserved; non-finite dimensions fall back to the normal default size.
- Quick setup keeps language-save errors visible above its scrolling review
  without shifting navigation. Reduced motion also disables automatic scroll
  animations throughout the window and restores normal scrolling when disabled.
- Pages open directly into their content. Settings tabs and cards use the full
  workspace width. Sampling age and the process Inspector menu are in the footer.
- Service thresholds use aligned setting rows with associated accessible labels.
- Installed application and container tables follow the selected row density.
  Container selection highlights the full row and accepts clicks on its values.
- Table separator controls are also available in Appearance settings. Startup
  scope labels use readable account names and the selected-entry toolbar wraps.

## [0.29.0] - 2026-11-11

[Release scope and validation](docs/0.29.0-review.md)

### Added

- 22 more interface languages, for 27 in total: Simplified and Traditional
  Chinese, Hindi, Bengali, Brazilian Portuguese, Russian, Indonesian, Japanese,
  Marathi, Vietnamese, Telugu, Swahili, Filipino, Tamil, Korean, Italian,
  Gujarati, Kannada, Polish, Ukrainian, Dutch and Punjabi (Gurmukhi). The Windows
  language option recognizes them, each loads only when shown, and Chinese,
  Japanese and Korean use the matching Windows font. Right-to-left languages
  remain unavailable until the GUI toolkit supports bidirectional text.
- Optional numeric notification-area icons for CPU percentage, memory percentage
  and a selected temperature sensor. Configure each icon, source, refresh interval
  and logo visibility under Settings / This window. Hidden-window logic updates
  the values; missing or stale samples render dashes. Icons share the existing
  Show/Notifications/Exit menu and retain a recoverable logo fallback.
- Device workspaces with bounded recent charts, exact identities, missing-data
  states and read-only storage, GPU, network, CPU, memory and battery telemetry.
  Query NVMe health through Windows storage properties; expose temperature,
  endurance and lifetime counters when the controller permits it.
- Current-user Store inventory and optional signed Microsoft WinGet discovery.
  Review up to 16 selected source/ID/version updates and recheck each identity
  before requesting its interactive installer. Installation VM validation pending.
- Persistent five-second resource/contributor history with recorded protection
  actions, representative replay moments and reviewed diagnostic JSON copy.
- Local file/folder drop and Restart Manager owner investigation, with explicit
  scan limits and identity-safe navigation to existing process controls.
- Visual process rule editor, action/threshold controls, pure-engine simulation
  and reviewed Work/Game/Battery policy profiles.
- First-run guide, keyboard reference, opt-in global show/hide shortcut, window
  repaint intervals and Mbps selection for device charts.
- Upgrade coverage from the preceding 0.28.0 MSI, alongside the existing pinned
  baselines, on disposable Windows CI runners.

### Changed

- IPC protocol 16 adds incident replay. Upgrade the GUI, CLI and service together
  with the MSI or bundled installer; protocol 15 clients/services are rejected
  during the handshake rather than receiving unsupported replay requests.
- Rework device navigation with per-device sparklines and independently scrolling
  selection. Disk Details separates measured health, endurance, temperature,
  available NVMe spare capacity, lifetime counters, specifications and raw health
  fields. GPU Overview shows stable engine and dedicated/shared-memory graphs;
  memory shows a composition bar only when both used and available are known.
  Compact layouts retain the same controls and square, padded sections.
- Refine all desktop views through shared graphite/light surfaces, raised page
  headers, quieter inset navigation, aligned resource readings and padded section
  cards. Give service settings a responsive two-column layout while preserving
  compact-window actions and square geometry.

- Present RustWTM as an MIT-licensed oxog.net project maintained by OXOGNET OÜ,
  Estonia, across the desktop About page, documentation and executable/installer
  metadata. Use the active rustwtm.com and rustwtm/rustwtm project links.

### Fixed

- Confirm zero-state TCP rows against the operating system's listener-only table
  before identifying them as listeners. Unconfirmed rows retain their unknown
  state; raw zero is never globally reclassified. Bound table allocation and
  growth retries even when an API reports an unreasonable required size.

## [0.28.0] - 2026-11-10

[Release scope and validation](docs/0.28.0-review.md)

### Changed

- Discover updates and installer releases by the existing GitHub repository ID,
  preserving the source across owner/name transfers without a manual cutover.
  Keep discovered recovery links and asset/checksum pairs together, bound release
  metadata reads and exercise transfer scenarios in CI.
- Prepare canonical project links, installer metadata and update endpoints for
  github.com/rustwtm/rustwtm, with rustwtm.com as the project website. Upgrade CI
  follows the repository identity supplied by GitHub Actions.

### Added

- Add dedicated hardware specifications and installed desktop application pages.
  Show system/BIOS, processor cache/clock and disk firmware details; provide
  application search, scope filters, sorting and registered uninstall handoff
  with confirmation and registration revalidation. Package updates remain pending.
- Search all desktop pages by name or description with Quick navigation
  (Ctrl+K). Open a result with the mouse or arrow keys and Enter; Escape closes
  the dialog. Existing filters, drafts and confirmation shortcuts are preserved.
- Show reported RAM generation and module form factor in system identity cards,
  hardware details and the copied hardware summary; unsupported codes remain
  unknown instead of being inferred from a product name.

## [0.27.2] - 2026-11-10

### Fixed

- Copy the actual hardware inventory from System overview, including model,
  manufacturer, RAM module, disk and graphics details. Keep copying disabled
  until inventory is available; never substitute current utilization readings.

### Improved

- Apply a shared page gutter and section spacing to every desktop tab. Align
  form headings/navigation with their content; remove stacked card margins and
  keep raw configuration editing at full width.
- Unify tab/selector styling, distinguish primary actions and group window
  settings into readable cards. Use consistent resizable tables for user
  sessions and managed processes, retaining scrolling and action confirmations.

## [0.27.1] - 2026-11-10

### Improved

- Refine both desktop themes with explicit neutral control states, quieter
  navigation and card boundaries, more legible secondary text, lighter heat maps
  and a consistent footer scale. Align settings controls in wide windows and
  stack them in compact windows; simplify chart legend typography and keep
  resource colours focused on the readings.

- Give desktop cards small gutters while preserving square corners and joined
  table cells. Sortable table headers now paint and respond across the full cell.
- Toggle startup apps directly from their status switch; filter services by
  running/stopped state; adjust service percentage thresholds with sliders.
- Place the navigation toggle in the brand header and separate footer connection,
  resource and action information into compact rows with inline notifications.
- Show CPU, motherboard, RAM module, disk and GPU identities from a bounded,
  read-only Windows inventory, loaded off the UI thread once per window.
  Embed identities in the system inspector resource cards and group identical
  RAM modules; match disk models by physical disk index.

- Align page-level toolbars and gutters across all desktop views; group limit,
  kill-list and service editors into readable sections; use adaptive About cards.
  Restore missing header/numeric-cell padding and horizontal scrolling for
  history and configured rule lists so compact-window actions remain reachable.

- Use square, adjoining charts, tables, cards, toolbars and dialogs, separated
  by fine boundary lines. Restore measured content padding and control spacing
  while keeping neighbouring panels and table cells joined.
- Add Appearance, Process workspace and Charts and history settings, with
  remembered scale, row heights, reduced animation, sidebar layout, resource-card
  height, table behavior, column profiles, chart range/grid/fill/events/cursors,
  reset actions and independent settings-page scrolling in all five languages.

- Add an adaptive system/process inspector with saved visibility modes, a
  read-only system overview and explicit summary copying.
- Show complete system totals above sortable process columns, independent of
  row filters; clarify physical-memory, process-I/O and adapter-total scopes.
- Group the process-view selector, calm table row backgrounds and enlarge
  resource-strip values while retaining compact layouts.
- Refine the system pane with compact vector-icon facts, utilization tracks,
  visible system counts and explicit unavailable readings; distinguish reading
  values from units typographically and retain accessible close controls.

## [0.27.0] - 2026-11-09

### Added

- Shared CPU, memory, disk, network and GPU resource cards above Processes,
  with keyboard-accessible navigation and a saved visibility preference.
- Live process inspection that holds identity-based row order under the pointer
  and while menus or dialogs are open, while resource values keep updating.
  List, tree and Apps membership reconcile new/exited processes and PID reuse;
  F6 retains its separate frozen-snapshot behavior.
- Basic, CPU, Memory, I/O, Network and Diagnostics column profiles, a searchable
  transactional column editor, accessible ordering and saved column layouts.
  Unknown future column identifiers preserve compatible preferences.
- Timestamp-based Performance timeline with covered 1/2/5-minute ranges,
  synchronized cursors, pinned inspection, zoom/reset, keyboard stepping,
  recent event markers and return to live. Sampling gaps and invalid values
  remain unavailable instead of appearing as zero activity.
- Focused CPU, memory, GPU, network and disk views with saved resource selection,
  CPU performance-tier filters and searchable current GPU engine types.

### Improved

- Coordinated dark surfaces, resource colors, selection and process inspector
  hierarchy, with primary actions near process identity and current load.
- Compact process filters, layouts and scroll behavior, plus localized controls
  and synthetic visual coverage in all five supported languages.
- Portable packages include the documentation's screenshot previews and logo.

### Scope

The timeline uses the existing bounded recent samples. Physical device-specific
history, persistent system history and the remaining desktop roadmap milestones
are not included in this release. Service policy and IPC contracts are unchanged.

## [0.26.2] - 2026-11-06

### Added

- Optional Windows Task Manager replacement in Settings → This window, with
  `Ctrl+Shift+Esc` opening or bringing forward RustWTM. Enabling requires an
  elevated window and an administrator-protected installation. Existing foreign
  replacements/image filters are preserved. The setting is off by default.
- `wtm task-manager` reports the current integration; `--enable` enables it and
  `--restore` removes only this installation's owned registration. Uninstall
  restores the Windows launch path before removing binaries, including when the
  service was already removed. Cleanup failures keep the installation files.

### Fixed

- Keep port menus on their original listener when a refresh inserts rows;
  close stale menus if the protocol, owning PID or process creation time changes.
- Keep process and app context menus attached to their original targets when
  live sorting moves rows; an old menu cannot transfer to a reused PID.
- Keep background launches visible when the notification-area icon cannot be
  created, so the window remains accessible without a tray icon.
- Monitor/Protect controls now handle valid quoted TOML keys and omitted default
  mode keys, preserving comments and unrelated rule text when saving.

## [0.26.1] - 2026-11-05

### Fixed

- Reject incomplete or malformed trailers in chunked Docker HTTP responses.
- Restore existing governor throttles when an application becomes exempt.
- Retain failed rollback requests and original settings until reconciliation
  succeeds; retry them on live-process ticks and preserve other active sources.
- Keep process rollback information when termination fails, so later restores
  can still undo priority, efficiency and limit changes.

## [0.26.0] - 2026-11-04

### Improved

- Disk analysis opens in its own page instead of moving below the live file
  activity list. Folder, largest-file and file-type results scroll within the
  available window height; returning to disks and reopening preserves results,
  expansion and scroll position. Folder columns fit compact windows.
- Reopening analysis while an earlier scan is still pending retains the worker
  instead of accumulating scans blocked on filesystem access.
- Remember administrator mode after an elevated launch, for manual reopen and
  optional Windows sign-in startup. Fixed current-user tasks require a protected
  installation path, highest interactive privilege and administrator-owned task
  ACLs; portable builds retain the normal UAC fallback. Settings expose both
  preferences and report save failures. Uninstall removes owned launch tasks.

### Distribution and validation

- Optional Azure Artifact Signing with OIDC in a separate signing job: sign the
  four own executables, rebuild/sign MSI, verify trust/publisher/timestamp, then
  compute final ZIP/MSI digests. Configured signing failures block publication.
- Final-artifact GitHub provenance and verification of a real CI installer.
- Localized GPU rendering CI with four-DPI gauge galleries and screenshot artifacts.
- Dedicated clean-VM upgrade/repair/downgrade rejection checks with configuration
  and SQLite history retention, alongside existing fresh-install tests.
- Estonia company/individual signing guidance and an evidence-based completion
  roadmap. No public-trust certificate or physical hardware certification is
  implied by these workflow definitions.

## [0.25.0] - 2026-11-04

### Improved

- Resource gauges render complete, smooth circles at different DPI scales,
  with round progress caps, an inner rim, fine scale marks and resource colors.
  Fixes the four flat edges caused by the track stroke extending past its clip.
- Overview resource cards have clearer values, more graph space, subtle grid
  lines, fading area fills and visible latest samples. The same sparklines
  improve container histories and per-core tiles.
- Performance graphs use a lighter grid, clearer resource lines and quieter
  fills; per-core tiles reflect load intensity. Visual-review fixtures include
  timestamps so the full performance histories are visible during review.

## [0.24.1] - 2026-11-03

### Added

- Publishes the Docker container monitoring introduced in 0.24.0: the Containers
  page, Overview summary, CPU/memory histories, network/disk rates, Compose
  filters, ports, health and bounded read-only logs in all five languages.

### Fixed

- Classify native named-pipe wait timeouts correctly even when Windows' whole
  millisecond wait expires before the request's high-resolution deadline.
  Cancellation and draining still complete before releasing I/O buffers.
- A deterministic regression covers native timeout and zero-millisecond poll
  codes independently of wall-clock scheduling, alongside the silent-peer test.

The 0.24.0 source tag is retained for traceability; its release workflow stopped
at the timeout regression, before publishing any downloadable assets.

## [0.24.0] - 2026-11-03

### Added

- Containers page for read-only Docker Engine monitoring: search by name, image,
  ID or Compose project, filter by project and running state, and sort the list.
- Per-container CPU, memory/limit, network and disk rates, bounded CPU/memory
  history, IPv4/IPv6 port mappings, health, start time, restart count and the last
  200 log lines with full-text copy. Overview includes a Docker summary and link.
- Active local Docker context discovery, including Docker Desktop Linux and
  Windows named-pipe endpoints, DOCKER_CONTEXT, DOCKER_HOST and DOCKER_CONFIG.
  Unsupported remote endpoints show an explicit diagnostic.
- Container controls in English, Turkish, German, French and Spanish,
  with compact/wide layouts and light/dark themes.

### Reliability

- Docker uses a separate lazy worker and read-only Engine API requests under
  the interactive user's rights. Requests have deadlines and byte caps; pending
  pipe I/O is cancelled and drained safely. No Docker CLI subprocess polling.
- First, missing, repeated, reset or stale samples cannot manufacture zero usage
  or traffic rates. Sampling is fair and bounded, histories are capped, and
  failed statistics remain marked until a successful reading.
- Docker failures retain an explicitly stale snapshot; leaving the relevant
  pages pauses polling. Selected-container replies are checked against identity.
  No container control operations, service protocol changes or new dependencies.

## [0.23.0] - 2026-11-03

### Added

- Search the Events page by process name, PID or message, including translated
  messages. Combine search with severity filters and clear it in one click.
- Open an event message with a click or keyboard activation to read its full,
  selectable text in a bounded details card, and copy it without truncation.
  Details remain open while filtering and close when their event is evicted.

### Improved

- Events controls use a separate card and a matching-result count. Navigation
  rows show an explicit keyboard focus outline in both themes.
- New event controls are translated into Turkish, German, French and Spanish.

### Fixed

- Failed process controls remain failures on retry instead of being reported as
  successful without another attempt. Applied-state summaries now reflect only
  successful operations, retaining independent state after partial failures.
- Disabling and re-enabling memory protection or the rescue core before the
  next sample resets the observation timer. Time spent disabled cannot cause
  an immediate memory trim or rescue-core engagement. Existing trim cooldowns
  and release behavior are preserved.
- IPv6 TCP and UDP endpoints preserve their interface scope identifiers, so
  link-local addresses retain the interface needed to identify the endpoint.

## [0.22.0] - 2026-10-29

### Improved

- The Users table scrolls both ways, keeping long account names and larger
  session lists usable in compact windows.
- Overview resource cards open their matching performance graphs with one
  click or keyboard activation. Cards expose their current values to screen
  readers and show a visible focus outline.
- The status toolbar wraps to fit small windows. Operation messages have a
  separate, truncated row with the full text available on hover, keeping
  task-launch and administrator actions visible even after long errors.

### Fixed

- Keyboard navigation and selections opened from other pages reveal the
  selected process in long lists without overriding later manual scrolling.
- The first new service notification is delivered even when the initial
  event backlog is empty. History is fetched once per connection, and
  reconnecting still keeps old notifications silent.
- Old or failed monitoring samples no longer trigger CPU overload popups.
  Repeated cached readings do not count as sustained load, and a monitoring
  gap starts a new observation window.
- Turning the CPU governor off and back on resets its overload and recovery
  timers, so time spent disabled cannot trigger immediate throttling.

## [0.21.0] - 2026-10-26

### Fixed

- Match-all kill and suspend rules cannot bypass the safety check by adding
  an empty or stars-only command-line filter. Broad kill-list entries also
  require a command-line filter that actually narrows the selected programs.
- Wildcard patterns keep matching when a command line contains a literal `*`.
  Rules and kill-list filters previously missed matching commands after
  treating that character as the pattern's star instead of its input.
- An IPC client that panics returns its connection slot, so failed clients
  cannot permanently reduce the service's available connection quota.
- The GUI navigation test waits for its own process in a service snapshot,
  rather than treating a cached snapshot from before test startup as ready.

### Changed

- Release builds verify that the tag, Rust workspace, hardware provider and
  dated release notes agree before building. Format, Clippy and documentation
  checks now gate publication alongside tests, using the committed Cargo lockfile.

## [0.20.2] - 2026-10-23

### Fixed

- `wtm` commands and Telegram's /kill, /info, /suspend and /wait match
  process names case-insensitively beyond ASCII (`çizim` is `Çizim.exe`), as
  /find already did.
- `wtm app-limit set` and `remove` find an app's limit whatever the case of
  its name; a limit set under another case used to be added a second time,
  and its budget ignored.
- Settings and the Overview's protection levels change a configuration that
  writes its tables inline (`governor = { enabled = true }`) or with dotted
  keys; before, the change was refused, and a level button did nothing.
- Game mode no longer starts for an ordinary maximized window (a browser, an
  editor) on a monitor without a visible taskbar: with the taskbar hidden
  automatically, or on a second monitor, such a window covered the whole
  monitor and counted as full screen.

## [0.20.1] - 2026-10-22

### Fixed

- A rule or kill-list entry that ends or suspends `*.exe`, `**`, `*.*` or
  `match.path = "*"` is refused like `*`: such a rule ended every
  unprotected program as it started. A command line (or a narrower name or
  path) still picks programs out, e.g. `*.exe` with `cmdline = "vitest"`.
  A configuration holding such an entry no longer loads; the service runs on
  its defaults in dry run and says why.
- App limits on names that are not plain ASCII (`Çizim.exe`) are applied;
  before, they planned the processes but capped nothing, and the Limits tab
  and `wtm app-limit list` showed them without usage.
- Turning game mode, or its power plan option, off while a game is in front
  puts the previous power plan back at once instead of when the service
  stops.
- A program added to the rescue core's exemptions while it is engaged gets
  every core back at once, not when the load recovers.
- Insights: a second finding with actions (memory growth after chronic CPU)
  reaches the instances already running, and a finding that clears takes its
  actions back while another one stands.
- The stuck-swarm cleanup never ends copies of RustWTM's own programs.
- Updating works from a user folder with a typographic apostrophe
  (`C:\Users\O’Brien`); such a quote could end the quoted path in the
  update scripts.
- Telegram: when the bot cannot answer a button press in time, it still
  reports what the press ended or suspended.

## [0.20.0] - 2026-10-22

### Changed

- Stopping, restarting or disabling a service and blocking a program's
  network access are asked first.
- Snapshots and the service's recent points carry the time they were
  measured (IPC protocol 15). The data age and the out-of-date warning use
  it, so a snapshot received again from the service's cache ages instead of
  reading as new; the age now reads *Data measured N s ago*.
- Network, Services and Ports searches clear with Escape or a ✖ button as
  the process search does; Network and Ports say when nothing matches and
  offer to clear the search; table toolbars wrap in a narrow window.
- Performance and process graphs place each point at its measurement time:
  a slower `sample_interval_ms` or a delayed sample keeps its real place on
  the time axis, and a snapshot received twice is drawn once.
- The block list refuses programs whose blocking would break signing in,
  elevation, services, consoles or installers (`consent.exe`,
  `svchost.exe`, `msiexec.exe` and others). A rule's `cpu_cap_relative`
  needs `when.cpu_above`, which is also the least it resolves against.
- The MCP server offers `create_time` as text: JavaScript clients round it
  as a JSON number, which a rounded value still matches.

### Security

- Policies acting on their own (kill list, rules, governor, game mode,
  insights) never end or suspend `svchost.exe` or RustWTM's own programs;
  the config refuses such kill-list entries and rules, and a `*` name with
  kill or suspend. Insights no longer touch service processes (session 0).
- MCP control tools require `create_time`, so a process that took the PID
  since the listing is never changed; `wtm panic` and `recent_events` use
  only the installed service's pipe, not one a program took while the
  service is not running.
- `wtm-service install` refuses a program folder that others than SYSTEM,
  Administrators and TrustedInstaller can change, or a folder above it they
  could rename or take: whoever can replace the program gets SYSTEM. Set
  `RUSTWTM_ALLOW_ANY_INSTALL_DIR=1` on a development machine to install from
  a build folder. No folder on the way may be a link.
- `install.ps1` makes the install folder admin-only before copying, through
  handles and without following links (`wtm-service prepare-install-dir`
  sets aside what is not only administrators' and refuses a folder others
  could move, or one reached through a link), refuses stray DLLs, checks
  and copies the download from an admin-only folder, and `uninstall.ps1`
  continues from a fresh admin-only folder instead of a fixed name in the
  user's temp folder. Both delete folders without following links in them.
- The updater checks the installer again after copying it to a folder only
  administrators can reach, and installs that copy: the download in the
  user's temp folder could be swapped after it was checked.
- The hardware provider no longer unpacks native libraries to a temp folder
  (as SYSTEM possibly `C:\Windows\Temp`, where .NET would reuse files planted
  beforehand); they ship next to it.
- Releases are built with read-only permissions, without a build cache and
  with third-party actions pinned to a commit; only a separate job that runs
  no project code may publish.
- The service makes sure its data folder is its own before it reads it: a
  folder (or anything in it) owned by someone else, writable by others, a
  link or a file with a second name is set aside under an unguessable name
  and created anew, without following any link. If that cannot be done the
  service stops with a service-specific error instead of running on it.
- Clients no longer trust the service pipe while the service is installed
  but not running, and the service keeps its pipe name even when a client
  vanishes before it is accepted.
- Protection rules judge the image of the process actually opened, not the
  name a request gives (also for refusing to dump `lsass.exe`).

### Fixed

- Limits a failed lift left on a process are lifted again on the next tick
  and when the service stops, instead of staying for good.
- An app limit whose launcher exited before its child was counted is lifted
  rather than dropped with the child still capped.
- Changing the governor, memory guard, insight or game mode settings lets go
  at once of what they applied (as rules already did): a newly exempt app
  is no longer kept throttled.
- A failed history query keeps the insight findings instead of lifting and
  re-announcing them all.
- Setting the clock forward no longer makes every copy of a crowd old enough
  to end.
- *Why won't it end* and the module list check the process's start time and
  hold it open while they look, so a PID taken by a later process is never
  described as the one asked about.
- Downloads and Telegram answers are limited in size and total time: a
  server sending without end can no longer grow the service's memory or
  hold it.
- Reading a command line retries when the process changes it meanwhile;
  restarting a service waits when its status cannot be read.
- `wtm kill --tree` and `free-port --tree` no longer report failure for
  children that ended with their parent, and `free-port` lists every
  failure of a tree, not the first.
- MCP: answers to the client and malformed messages are handled as JSON-RPC
  requires (`-32600`, unknown tools `-32602`), and *why not responding*
  says when its analysis is incomplete.
- The Ports tab no longer ends a program missing from the process list (it
  could have been a later program with the same PID); it says to try again.
- Without the service, "Calm them all down" spares the app in front as it
  does with the service.
- The Network tab narrows to the selected process only while that process
  runs (not a later one with its PID), and offers *Show all*.
- The Apps view adds up the network rates of an app's processes.
- The Disks tab checks a typed folder off the window's thread: a sleeping
  network drive no longer freezes the window.
- GPU engine load per type is its busiest engine, as in Task Manager: two
  video engines at 60% each read 60%, not 100%; a process shows its busiest
  engine instead of the sum of engines of one type.
- Trace sessions no longer pile up (Windows allows 64): a window waits for
  its worker to stop its sessions when it closes, its own disk trace stops
  after 30 s unread or once the service answers, the service clears those
  closed windows left every 10 minutes, and session names carry the owner's
  start time so a reused PID no longer keeps an orphan alive.
- A power plan game mode switched is put back after a crash too: it is
  remembered on disk while replaced and restored at the next start or on
  uninstall, instead of leaving the machine on High performance.
- The service stopped accepting clients for good after 16 client threads
  failed to start (for example during a memory shortage); a failed start now
  gives its slot back.
- A connection's announced frame length no longer reserves up to 32 MiB
  before any of the body has arrived.
- Unblocking a program deleted a `Debugger` value another program had put
  in its place, and failed outright when RustWTM's own value was already
  gone.
- App history lost the earlier part of a minute written twice (the service
  restarted within it, or the clock went back); the parts are now merged,
  weighted by sample count.
- An update check started while an update was installing replaced the
  install's progress and offered the install again.
- A priority or efficiency mode rolled back to the value from before an
  unrelated earlier limit instead of the one in place when RustWTM took it.
- *End process tree* on a PID reused by a newer process ended that
  process's children.
- A process whose exit code is 259 was reported as still running, and a
  window title longer than 63 characters could match a different window.
- Panic, *End all* and *Calm them all* lost requests past the service's 16
  clients and showed only the last success; requests now go in order over
  one connection and failures are reported.
- Removing or editing a rule left what it applied in place; switching from
  dry-run to enforcing never acted on processes already running.
- A network adapter coming back up showed a burst of its whole traffic
  since boot; a failed sensor provider was never started again; lifting a
  CPU and memory limit stopped at the first failure and lost the job.
- App history counted an app's CPU only over the samples it was seen in,
  so a short-lived helper looked like a chronic hog; fully throttled
  processes held the governor's slots.
- Wait-chain requests behind a walk stuck in a frozen process each left a
  thread blocked; process icons were cropped on scaled displays.
- The first local sample after losing the service averaged over all the
  time the service was used; limits set without the service could not be
  lifted once it connected; acting on a process that is not shown replaced
  the details of the one that is.
- The kill list saved an edit over whichever entry had moved into its
  place; kill and limit forms emptied before the save was confirmed;
  Settings saved over changes made elsewhere meanwhile without a warning.
- `wtm kill <name> --tree` failed on matches inside another match's tree;
  `wtm free-port` could end a process that got a port owner's PID.
- MCP server: a process started since the service's last snapshot was
  reported as missing; a line that is not UTF-8 ended the server; batches
  and non-object messages got no answer; `network_connections` with a
  malformed `pid` listed every process's connections.

## [0.19.0] - 2026-10-21

### Added

- `wtm-service cleanup` removes RustWTM's blocked-program entries and its
  firewall rules; the MSI runs it on a full uninstall and
  `wtm-service uninstall` (used by `uninstall.ps1`) runs it too.
- The MSI asks a running RustWTM window to close before it removes or
  replaces files.
- `wtm list`, `wtm info` and `wtm ports` take `--json`.
- Snapshots say whether a process is suspended and whether per-process
  network traffic was measured; the service status carries the error of a
  configuration file it could not load (IPC protocol 14).

### Fixed

- Uninstalling left blocked programs pointing at a deleted `rustwtm.exe` and
  RustWTM's firewall rules in place.
- *Remove limits* reported success for a process RustWTM had not limited; it
  now says so.
- Resuming a process suspended several times left it frozen; resume now
  undoes every suspension.
- A client could suspend itself through the service and freeze.
- An invalid configuration at service start was only logged to file; it is
  now an event and part of the status.
- A priority or efficiency mode set by hand was undone when the governor
  later rolled back its own change.
- The hardware sensor helper kept running after the Sensors tab was closed;
  it now stops after 30 s without requests unless a fan profile is active.
- `wtm list`/`top` and the MCP server no longer present unmeasured
  per-process network traffic as 0 B/s. The MCP server measures CPU, disk
  and network over a fresh window instead of since the previous call (or
  uses the service's sample), and its control tools accept the
  `create_time` from `list_processes` to refuse a reused PID.
- The stale 0.13.0 review is no longer installed by the MSI.
- An Explorer window on a folder named RustWTM stopped RustWTM from
  starting; the single-instance check now uses a per-session lock and finds
  the running window by its program.
- *Restart as administrator* could end with no RustWTM running; the new copy
  waits for the old one to exit.
- With a newer service the window advised installing an older version; the
  advice and the status badge now name the actual problem.
- Events were listed twice after reconnecting to the same service.
- Ending processes or testing Telegram no longer holds up monitoring
  updates while the request runs.
- A RustWTM hidden in the tray now quits when Windows or an installer asks
  it to.
- Raw error codes on a service restart and command-line wording in the
  window's error messages are replaced by plain messages.

### Changed

- The window draws with OpenGL instead of wgpu: about 250 MB less memory
  and a 30% smaller program.
- Visual pass: readable status colours and visible bar tracks and text
  fields in the light theme; full column headers in every language with
  right-aligned numbers; one card title and sortable-header style; loading
  and empty states with text; a stale-data banner that dims the page; the
  data age on the subtitle line; a gear icon for Settings; labels before
  controls in the power and cooling forms; translated priority, startup and
  finding names; level filter and sorting in Events; a *⋯* menu for the
  busiest apps' actions.
- Processes marks suspended processes and shows "—" for network traffic
  that is not measured; Settings and the Overview show why the service
  could not load `config.toml`.
- Ctrl+Tab and Ctrl+Shift+Tab switch pages, Ctrl+F searches Services,
  Network and Ports, and Esc closes the process details.
- The *More below* hint also shows on Performance, About and the process
  details.

## [0.18.1] - 2026-10-21

### Changed

- Settings: split into pages chosen at the top (*This window*, *Service
  settings*, *config.toml*, *Telegram*) instead of one long scrolling page;
  the `config.toml` editor fills the window.
- Pages and lists that continue below the visible area (the Disks tab, the
  space analysis tables, the config editor and other long pages) fade at the
  bottom and show a *More below* button that scrolls further.

## [0.18.0] - 2026-10-21

### Changed

- Performance pass across every crate, measured with new ignored timing tests
  (2000 synthetic processes):
  - Policies: one tick of rules, limits, kill watch, insights and the other
    policies costs about 2 ms instead of 55–70 ms. Wildcard matching no longer
    allocates, and per-rule state is kept only for processes a rule matches.
  - Window: the process table is filtered, grouped and sorted only when the
    data, search, filters or sort change, not on every frame; a frame of the
    Processes tab takes about 1 ms instead of 2–3.5 ms.
  - Service: snapshot, status and recent-event replies are encoded straight
    from shared state instead of copied first; history samples and queries
    allocate far less (History tab query 3–4 times faster); the start watcher
    runs only when a rule needs it.
  - System queries: GPU and disk counters, process snapshots, connection
    tables and the disk and network traces reuse their buffers and make fewer
    calls; per-event maps use a faster hasher.
  - Space analysis: workers share folders at every depth, so one huge folder
    no longer runs on a single thread (about twice as fast there).
  - Process tree lookups and sorting by name are 6–10 times faster.

## [0.17.0] - 2026-10-21

### Added

- Processes: *Started in the last N min* lists only recently started processes
  (presets from 1 minute to 4 hours, or any number of minutes) and shows the
  *Running for* column. *More filters* adds disk-active (1 MiB/s+), GPU-active
  (5%+) and session (user apps, or services and system in session 0) filters;
  active filters show as removable chips and combine with the quick filters
  and search.
- Disks tab: drives with label, file system and free space; live activity per
  physical disk and the processes with the most disk I/O; and a space analysis
  of any drive or folder with a folder tree (sizes, share of parent, file
  counts), the largest files and space per file type, with *Show in Explorer*.
  Scans run on background-priority worker threads, can be stopped, report
  unreadable folders and never follow junctions or symbolic links.
- Disks tab: *Files being read and written* per program, from a kernel ETW
  trace that runs only while the tab is open (service or administrator).
  Without administrator rights the service shows only your session's programs.
- Not responding programs: marked in Processes (with a quick filter) and on
  the Overview; *Analyze wait chain* in the details panel shows what their
  blocked threads wait for and flags deadlocks.
- *Why won't it end?*: protection, drivers that withhold the right to end it,
  critical processes and the programs still holding it open.
- *Modules*: loaded DLLs with their Authenticode or catalog signer, unsigned
  and invalid ones first.
- Network bytes per process (ETW in the service, or in the window when run as
  administrator): a *Network* column, details rows and the busiest programs in
  the Network tab. *Close* resets an IPv4 TCP connection.
- *Block network access*: two Windows Firewall rules per program, grouped as
  RustWTM; listed with *Unblock* in the Network tab.
- Game mode (`[game_mode]`): while a full-screen app is in front, busy
  background apps get below-normal priority and efficiency mode, optionally the
  High performance power plan; rolled back when it ends or the service stops.
  Only apps in the game's own session are calmed, never services or other
  users' apps.
  Shown on the Overview and in the status bar, configurable in Settings.
- Handle and thread leak findings in the app history (report only).
- `wtm mcp [--allow-control]`: a Model Context Protocol server on stdio for AI
  assistants, read-only unless `--allow-control`.

### Changed

- Memory dumps are written from a process snapshot (the process is frozen for
  milliseconds), falling back to a live dump; lsass and LsaIso are refused.
- IPC protocol version 13: foreground reports carry full screen, status
  carries game mode, and connection closing, firewall and disk activity
  requests were added. Install the service of the same version.
- Usage history stores average handles and threads per app; older databases
  are upgraded in place.

## [0.15.0] - 2026-10-21

### Added

- A monitoring-data receipt age on every GUI page, with a stale-data warning
  after a sampling failure or a delayed update. The last received values remain
  visible. The timeout allows slower sampling intervals; successful updates
  clear the warning. All five interface languages are supported.
- Resources reserved for RustWTM (`[reserve]`): while the CPU is overloaded a
  rescue core is kept free for RustWTM and Windows by moving other programs off
  it with CPU Sets, and handed back when the load recovers. The service keeps
  `working_set_mb` resident and opts out of EcoQoS; the window runs above
  normal priority with 64 MB resident. Shown on the Overview and in the status
  bar, configurable in Settings.
- Window drawing times on the About page, and `RUSTWTM_FRAME_REPORT=<file>`
  to benchmark every page and write per-page frame timings.

### Changed

- The window reads command lines and image paths of new processes without
  holding the data lock it needs for every frame, so a burst of new processes
  no longer stalls drawing. The About logo is uploaded once instead of every
  frame, and the Overview cards line up at equal height.
- IPC protocol version 12 (status carries the rescue core).

## [0.14.0] - 2026-10-21

### Added

- GUI and desktop notifications in English, Turkish, German, French and Spanish.
  The language selector applies immediately and persists per Windows user;
  the default follows the Windows UI language. Missing translations fall back
  to English, while unknown/native diagnostic details retain their source text.
- Translation coverage and placeholder checks in the regular test suite,
  five-language page/navigation tests and optional visual reviews in both themes
  at wide and compact sizes.
- 96 and 128 px sizes in the embedded product icon, alongside the existing
  16, 20, 24, 32, 48, 64 and 256 px sizes; executable resource verification.

### Changed

- IPC remains protocol 11.
- Navigation width follows translated labels; saved actions, process identities
  and service configuration keys remain language-independent.

## [0.13.1] - 2026-10-21

### Added

- Hybrid CPU topology from Windows CPU Sets: `wtm cores [--json]`, processor
  group/core identifiers and relative P/E/LP-E tiers without hard-coded class values.
- `wtm affinity <target> --pcores|--ecores|--lp-ecores|--all-cores` and a CPU core
  type menu in Processes. PID identity/protection checks remain enforced;
  processes spanning multiple groups are rejected rather than truncated.
- Performance graphs label hybrid tiers; uniform CPUs omit the hybrid controls.
- Explicit shared Windows frequency limits in Sensors & cooling and
  `wtm power show|limit|restore`. Administrator access and confirmation are
  required for writes. Original values are saved before mutation, partial
  failures attempt rollback, and detected external changes are preserved.
  These are power-plan settings, not per-PID MHz caps; class 1 is not assumed
  to mean E-cores.

### Changed

- IPC protocol 11 adds core-tier requests.
  Update the GUI and service together.

## [0.13.0] - 2026-10-20

### Added

- **Sensors & cooling**: device-grouped temperatures, RPM, power, voltage and
  clocks, current/min/max, recent samples, filtering and explicit stale/missing
  values; `wtm sensors [--json]` provides local read-only telemetry.
- Optional, packaged LibreHardwareMonitor 0.9.6 provider, with NVIDIA driver
  telemetry as a read-only fallback when the helper is absent.
- Capability-based manual duty and editable temperature curves, Quiet/Balanced/
  Performance presets, thermal full-speed override and hardware-default mode.
  Writes require administrator access, an enforcing service, fresh temperature
  and explicit confirmation. Drafts persist without reapplying on startup.
  Provider leases attempt default restoration after missed renewals/closed input;
  physical write and failure-recovery validation remains pending per hardware.
- **Pause process updates** (button or F6): inspect a stable process snapshot
  while monitoring, history, protection and alerts continue. Search, sorting
  and process actions remain available; actions retain PID-reuse checks.
- **Quick process filters**: high CPU (at least 5%, excluding System Idle),
  high memory (at least 512 MiB), and managed processes. Filters combine with
  search, include a matching-process count and offer a clear-filter empty state.
- Optional GPU visual review: `cargo test -p wtm-gui --features visual-tests
  render_release_review -- --nocapture` renders five pages in two themes and
  two window sizes to `target/visual-review` using synthetic data.
- **Stuck swarms are cleaned up** (opt-in): with `[swarm] end_after_mins`
  (Settings → Service settings → Swarm warning) the service ends copies of a
  swarm that have run longer than that, together with what they started
  (their console hosts), up to 100 per second, with one notification per
  round; in dry run it only reports them. The swarm card offers the same by
  hand: *End the N running over 10 min*.

### Changed

- Navigation uses consistent vector icons with accessible names, labelled
  groups and a clear active marker; page headings explain each view.
- Refined typography and light/dark surfaces, Windows UI and symbol font
  fallbacks, readable resource-text colours and named theme selectors.
- Overview and configuration pages scroll in short windows; the last row of
  overview metrics fills the available width. Processes supports horizontal
  column scrolling and a scrollable, closeable details panel.
- Process search also matches executable paths.
- Named-pipe protocol is now version 10; update the GUI, CLI and service together.

### Fixed

- Delete in a focused search field no longer opens an End task confirmation
  for the selected process. The process table owns the shortcut and respects
  text fields, menus and modals.
- A process start time far in the future no longer overflows.
- App-limit integration fixtures now wait for the ping child to be ready before
  changing its jobs or ending its parent, avoiding an intermittent startup race.

## [0.12.0] - 2026-10-20

### Added

- **Tell me when it exits**: right-click a process and pick *Notify me when
  it exits* (a long build, a download, a test run) for a desktop
  notification when it ends; in Telegram, `/wait 1234` or the button under
  `/info` sends a message instead (`/unwait` cancels). Waiting works in a
  report-only bot too.
- Telegram: `/restartsvc NAME` restarts a service.

### Changed

- **Overview**: five cards across the window (CPU, memory, GPU, disk,
  network), each with its last minute as a sparkline; the verdict sits in a
  coloured strip and also warns about swarms; protection, the busiest apps
  and recent actions are cards, the last two side by side on wide windows.
- **Graphs start full**: the service keeps the last five minutes of
  system-wide load, and the window fills its graphs from it when it
  connects instead of starting empty.
- **Settings**: the main service settings (enforcing or monitoring, CPU
  governor thresholds, memory guard, swarm warning, history) are a form;
  editing `config.toml` by hand moved under *Advanced*, and comments in the
  file are kept.
- **Performance**: slimmer disk and GPU engine bars with their figures beside
  them; the system summary moved to the shorter column.

### Fixed

- The swarm card and its notification had a run of spaces in the middle of a
  sentence.

## [0.11.0] - 2026-10-20

### Added

- **Telegram bot**: watch and control the PC from your phone. Set it up in
  Settings → Telegram (a token from @BotFather and the chat IDs allowed to
  use it; the bot tells strangers their ID). `/status`, `/top`, `/mem`,
  `/find`, `/info`, `/ports`, `/services`, `/swarms` and `/events` report;
  `/kill` (by PID or name), `/tree`, `/suspend`, `/resume`, `/free PORT`,
  `/panic`, `/startsvc` and `/stopsvc` act, ending only after a tap on
  *End*, with *End* buttons under every list. Alerts (CPU overload, swarms,
  the kill list) arrive as messages; `/mute` pauses them. The bot runs in
  the service, so it works with no window open; the token is kept in
  `%ProgramData%\RustWTM\telegram.toml`, readable only by administrators,
  and control can be switched off for a report-only bot. Protected Windows
  processes and service hosts are never ended.
- Everything Task Manager does is here too: **Create memory dump file** and
  **Search online** in the process menu (`wtm dump 1234` writes a full
  dump), **Restart** for services, and **Disconnect** / **Sign off** for
  users, each asking first.
- Processes: the details panel lists the ports the selected process listens
  on, with the tool they belong to and who can reach them, and opens the
  Ports tab.

## [0.10.0] - 2026-10-20

### Added

- **Swarm warning**: when one program runs in 150 copies or more (a tool
  that keeps starting helpers and never waits for them, such as a status
  probe launching `powershell.exe` every few seconds), the service sends a
  desktop notification and Overview shows who started them, how much memory
  they hold, and buttons to end them all, only those whose parent exited, or
  to add the program to the kill list. `svchost.exe` and other normal crowds
  are ignored; set `[swarm] min_count` and `exempt` in the configuration.

## [0.9.0] - 2026-10-20

### Added

- **Ports tab**: every listening TCP port (and bound UDP port, on request)
  with its program, PID, CPU and memory, the addresses it listens on, who can
  reach it (*This PC only*, *One network*, *All networks*) and how many
  clients are connected. Sort by any column, search, right-click to end the
  program or its tree, show it in Processes, open `http://localhost:<port>`,
  copy the address or add it to the kill list.
- **Developer tools & servers**: the usual ports of about 75 dev servers,
  databases, caches, queues, search engines, container tools, monitoring and
  AI tools, with whether they are in use and by whom; *Open* and *End* per
  row, *Show free ports too* for the whole catalog, and ports of your own to
  watch (remembered between runs).
- **Free a port**: type a port and end what keeps it busy, every program
  holding it at once. Windows' own ports (System, service hosts) are refused
  with the reason; programs that only relay a port for Docker or WSL carry a
  warning.
- `wtm ports [--udp] [--known]` and `wtm free-port <port> [--yes] [--tree]`.

## [0.8.0] - 2026-10-20

### Added

- **Updates inside the app**: RustWTM checks GitHub for a newer release at
  start and twice a day and shows a bar with *Update now*, which downloads
  the installer, verifies it against the SHA-256 published with the release
  (nothing is installed on a mismatch), runs it (Windows asks for
  administrator rights) and starts the new version. *What's new*, *Later*
  and *Skip this version* are on the bar; *Check for updates* is in About,
  and automatic checks can be turned off in Settings → This window. Copies
  not installed with the MSI get a download link instead.
- Theme choice (System / Light / Dark) in Settings → This window.

### Changed

- **A new look**: rounder, airier widgets in the logo's orange, refined
  light and dark themes, sections on cards.
- Performance: every resource in its own colour with filled graphs, a small
  history graph for each logical processor (as Task Manager shows them),
  coloured engine and disk bars, and a balanced two-column layout.
- Overview: ring gauges for CPU, memory and GPU.

### Fixed

- The taskbar and Alt+Tab show the RustWTM logo instead of the default
  window icon, also when RustWTM starts in the tray or as administrator.

## [0.7.0] - 2026-10-20

### Added

- **Kill list** (new tab, `[[kill]]` in the configuration, `wtm kill-list`):
  programs that may be ended, matched by name and optionally by command line
  (`node.exe` running `vitest`, but no other Node program). With a CPU
  threshold the service ends one that keeps using that much for a while and
  does not recover, optionally only while the whole PC is busy, together with
  the processes it started.
- **Panic button** (status bar, Ctrl+Shift+K, the overload alert,
  `wtm panic --yes`): ends everything on the kill list at once after showing
  what will be ended.
- Rules match on the command line too: `match = { name = "node.exe",
  cmdline = "vitest" }`.
- Right-click a process → *Add to kill list…*.

## [0.6.0] - 2026-10-20

### Added

- **Overload alert**: when the CPU stays at or above 90% for 5 seconds,
  RustWTM pops up above all windows (also from the tray) with the busiest
  apps and one-click fixes: *Calm them all down* (efficiency mode and lower
  priority for everything but the app in use), efficiency mode, limit to one
  core, pause or end per app, and turning on automatic protection. RustWTM
  raises its own priority while the alert is open, so it stays responsive.
  Close (quiet for 5 minutes), snooze for an hour, or turn alerts off;
  threshold and duration are in Settings → This window.
- The window's close button keeps RustWTM running in the tray (Exit is in the
  tray menu); RustWTM starts in the tray at sign-in (`rustwtm --background`),
  both switchable in Settings → This window.
- Starting RustWTM again shows the running one instead of a second copy
  (`--new-instance` starts another anyway).

## [0.5.0] - 2026-10-20

### Added

- **Heat map** in the process list: CPU, memory, disk and GPU cells are
  shaded by how much of the machine they use (Columns → Heat map turns it off).
- Keyboard: ↑ / ↓ move the selection in the process list, Delete asks to end
  the selected process.
- The details panel graphs the selected process's CPU and memory over the
  last two minutes (recorded for every process, so it shows at once).
- The tray icon shows the CPU load as a bar (green, orange from 60%, red from
  90%); its tooltip adds memory use.
- Performance: activity, read and write rate of every physical disk, and the
  load of every GPU engine (3D, Copy, Video decode, ...).
- The Overview says in one sentence how the machine is doing and which app
  is behind a busy CPU or a full memory.
- `wtm list` and `wtm top` add a line with GPU, network and disk rates and
  the busiest disk's activity.
- App limits warn (event and desktop notification) when a budget uses 95% of
  its memory, since its processes then fail to allocate memory; once more
  only after it dropped below 85%.
- The Limits tab shows CPU and memory use as bars against the budget (the
  fullest instance for per-instance budgets), orange from 75%, red from 95%.

### Changed

- The Performance tab is more compact: two sections side by side on wide
  windows, shorter graphs, and only the four busiest GPU engines (the rest on
  hover).
- The Limits, Settings and App history tabs say when the installed service is
  another version (instead of "not running").
- IPC protocol version 7 (system statistics carry disks and GPU engines);
  update the GUI, CLI and service together.

## [0.4.0] - 2026-10-20

### Added

- **Apps view** in the process list (next to List and Tree): one row per app
  with the totals of all its processes, expandable to the processes, with a
  menu that acts on all of them (efficiency mode, free memory, suspend /
  resume, limit, end all with one confirmation).
- Keyboard: Ctrl+F jumps to the process search, Escape clears it.
- **Performance** tab: load of every logical processor, network receive /
  send rate and total disk / I/O read and write rate, each with a history
  graph.
- The window remembers its size and position, the last tab, the navigation
  state, the process list view, sort and columns, and the sort of every other
  table (stored in `%APPDATA%\RustWTM\data\app.ron`).
- **Run new task** (status bar): start a program, folder, document or website,
  optionally with administrator rights.
- **Restart as administrator** (status bar and Overview) when the window runs
  without administrator rights, so every process can be controlled.

### Changed

- IPC protocol version 6 (system statistics carry the new counters); update
  the GUI, CLI and service together.

## [0.3.1] - 2026-10-20

### Fixed

- App limits no longer flood the event log with `Access is denied`: processes
  that already run in a job of their own (sandboxes, build tools such as
  cargo/rustc/git/bun started by an IDE or agent) cannot join an app budget;
  this is now noted once per app and shown as *N outside* in the Limits tab.
  Exited processes are ignored silently.
- Every RustWTM job object allows `CREATE_BREAKAWAY_FROM_JOB`, so limiting
  browsers, IDEs and sandboxed tools never prevents them from starting child
  processes.

### Added

- Collapsible navigation with icons: an icon-only rail on narrow windows (or
  on request), scrollable on short ones.

- Program icons in the process list and on the Overview, read from each
  executable once and cached.
- Left-hand navigation grouped into monitoring, protection and system,
  replacing the crowded tab bar; CPU / memory and the connection badge moved
  to the status bar.
- The Overview explains when the installed service is a different version
  and links the latest release.

## [0.3.0] - 2026-10-20

### Added

- **Overview** tab, the new start page: CPU / memory / GPU at a glance,
  one-click *Turn protection on*, CPU protection levels (Off, Gentle,
  Balanced, Strict), the busiest apps with quick actions (efficiency mode,
  limit, details) and the latest automatic actions.
- **Foreground protection** (`governor.protect_foreground`, on by default): the
  app you are working in, and everything it started, is never throttled and is
  released at once when you switch to it. The RustWTM window reports the
  foreground app; the service accepts reports only for the client's own
  session (IPC protocol 5).
- **About** tab with credits, version and links.
- **Logo and icons**: a gauge logo drawn in code, used for the window, the tray,
  the executables (with version information), the MSI / Apps list and the
  Start Menu shortcut, and the README (`assets/`).
- App history: *Limit <app>…* opens the Limits tab with a CPU budget suggested
  from the app's p95 usage.
- **Memory guard** (`[memory_guard]`, on by default): when RAM stays above
  90%, the biggest background apps have their working sets trimmed (nothing
  is closed or lost); never the foreground app. Manual *Free memory* in the
  process menu and on the Overview, `wtm trim <target>`.
- Limits tab: pick the program from the running apps (busiest first).
- Process list: *Command line* column (shown by default); the search box also
  matches command lines. Command lines are read by the GUI with the user's own
  rights, never sent by the service.
- `wtm list --cmdline` (`-c`) adds a COMMAND LINE column.

### Changed

- IPC protocol 5: the GUI, CLI and service must all be 0.3.

## [0.2.0] - 2026-10-19

### Added

- **App limits** (`[[limit]]`): a CPU (in cores) and/or memory budget per app,
  shared by all of its processes and everything they start (`scope = "group"`),
  or per top-level instance (`scope = "each"`), enforced with job objects by
  the service. New **Limits** tab in the GUI (with *Limit all <name>…* in the
  process menu) and `wtm app-limit set | remove | list`; the process list's
  Limits column shows app-limit membership.
- **Program blocking** (`block = ["app.exe"]`): listed programs never start
  (Image File Execution Options); Windows launches `rustwtm.exe --blocked`
  instead, which notifies the user. Only RustWTM's own entries are touched,
  and they are removed when the service stops.
- **Sorting everywhere**: every list sorts by any column (click a header, click
  again to reverse): Users, Network, Services, Startup apps, App history,
  Limits, managed processes, and the process list (now also by Limits).
- Process list: optional Commit, Working set, GPU memory, Session, Base
  priority and Running-for columns, chosen in the new *Columns* menu.
- **Settings** tab: edit the service's configuration with live validation,
  switch between dry-run and enforcing, save (elevated).
- `wtm config show | default | check <file> | apply <file>`.
- Process details show the command line and the user account (GUI details
  panel with *Copy command line*, `wtm info`); *Open file location* in the
  details panel and the context menu.
- Long-term history records per-app GPU usage; App history (GUI and
  `wtm history`) shows and plots it, and insights flag chronic GPU users
  (`chronic_gpu_percent`, `chronic_gpu_actions`; report only by default).
  Existing history databases are upgraded in place.
- Rule condition `gpu_above`, e.g. to suspend a background GPU miner.
- IPC protocol 4: `GetConfig` and `SetConfig` (admin only; validated, written
  atomically). Clients and service must both be 0.2.

### Changed

- Test line coverage raised to 98% (from 91%); the SCM integration test also
  collects coverage from the installed service process.

### Fixed

- Tree view: processes whose parents form a cycle (reused PIDs with identical
  start times) were missing from the list.
## [0.1.1] - 2026-10-19

### Fixed

- Memory-only job limits (`wtm limit --memory`, GUI *Limit memory*) failed
  with "process no longer exists": the limiter tried to disable a CPU cap that
  was never enabled. Errors other than a missing process are now reported as
  such.
- Clicking a process name (or any text) in a table now selects the row; selectable
  text previously swallowed the click.
- Tables in different tabs no longer share layout state.

### Added

- MSI package (WiX 5) attached to every release: installs the service with
  failure recovery, PATH entry and Start Menu shortcut.
- Headless GUI tests (egui_kittest), engine/IPC end-to-end tests and CLI
  integration tests, and real MSI / install-script installs in CI; line coverage
  is about 90%.

## [0.1.0] - 2026-10-19

First public release.

### Added

- **Process monitoring** via `NtQuerySystemInformation`: CPU %, private
  working set, commit, threads, handles, disk I/O rate, keyed by PID and
  creation time so PID reuse never mixes up processes.
- **GPU usage** per process (busiest engine %, dedicated memory) from the
  GPU performance counters.
- **Process control**: end task, end process tree, suspend / resume,
  priority, CPU affinity, efficiency mode (EcoQoS), hard CPU cap and memory
  cap through job objects. Core Windows processes, critical processes and
  RustWTM itself are always refused.
- **CLI `wtm`**: `list`, `top`, `info`, `kill`, `suspend`, `resume`,
  `priority`, `affinity`, `eco`, `limit`, `history`.
- **Service `wtm-service`** (LocalSystem, auto-start, restarts on failure):
  - CPU governor with sustain / recovery thresholds, step cooldown and an
    escalation ladder.
  - Rule engine (name / path wildcards, sustained CPU / memory conditions);
    unconditional rules react within ~250 ms of a process starting.
  - Long-term insights: per-minute per-app history in SQLite, detection of
    chronic CPU use and steady memory growth (slope + R² fit), automatic
    actions with rollback when a finding clears.
  - Per-source tracking (governor, rule, insight, manual) so one source never
    undoes another's limits; everything is rolled back on stop.
  - Dry-run by default, hot-reloaded `config.toml`, rolling log files,
    in-memory event log.
- **IPC** over a local named pipe with an explicit DACL, anti-squatting,
  server identity verification and admin-only control requests.
- **GUI `rustwtm`**: Processes, Performance, Governor, App history, Startup
  apps, Users, Services, Network and Events tabs; tray icon; desktop
  notifications for notable events.
- **Installer**: `scripts/install.ps1` / `scripts/uninstall.ps1`, release
  archives with SHA-256 checksums built by GitHub Actions.

[Unreleased]: https://github.com/rustwtm/rustwtm/compare/v0.41.0...HEAD
[0.41.0]: https://github.com/rustwtm/rustwtm/compare/v0.40.0...v0.41.0
[0.40.0]: https://github.com/rustwtm/rustwtm/compare/v0.39.2...v0.40.0
[0.39.2]: https://github.com/rustwtm/rustwtm/compare/v0.39.1...v0.39.2
[0.39.1]: https://github.com/rustwtm/rustwtm/compare/v0.39.0...v0.39.1
[0.39.0]: https://github.com/rustwtm/rustwtm/compare/v0.38.2...v0.39.0
[0.38.2]: https://github.com/rustwtm/rustwtm/compare/v0.38.1...v0.38.2
[0.38.1]: https://github.com/rustwtm/rustwtm/compare/v0.38.0...v0.38.1
[0.38.0]: https://github.com/rustwtm/rustwtm/compare/v0.37.1...v0.38.0
[0.37.1]: https://github.com/rustwtm/rustwtm/compare/v0.37.0...v0.37.1
[0.37.0]: https://github.com/rustwtm/rustwtm/compare/v0.36.4...v0.37.0
[0.36.4]: https://github.com/rustwtm/rustwtm/compare/v0.36.3...v0.36.4
[0.36.3]: https://github.com/rustwtm/rustwtm/compare/v0.36.2...v0.36.3
[0.36.2]: https://github.com/rustwtm/rustwtm/compare/v0.36.1...v0.36.2
[0.36.1]: https://github.com/rustwtm/rustwtm/compare/v0.36.0...v0.36.1
[0.36.0]: https://github.com/rustwtm/rustwtm/compare/v0.35.0...v0.36.0
[0.35.0]: https://github.com/rustwtm/rustwtm/compare/v0.34.0...v0.35.0
[0.34.0]: https://github.com/rustwtm/rustwtm/compare/v0.33.0...v0.34.0
[0.33.0]: https://github.com/rustwtm/rustwtm/compare/v0.32.0...v0.33.0
[0.32.0]: https://github.com/rustwtm/rustwtm/compare/v0.31.0...v0.32.0
[0.31.0]: https://github.com/rustwtm/rustwtm/compare/v0.30.4...v0.31.0
[0.30.4]: https://github.com/rustwtm/rustwtm/compare/v0.30.3...v0.30.4
[0.30.3]: https://github.com/rustwtm/rustwtm/compare/v0.30.2...v0.30.3
[0.30.2]: https://github.com/rustwtm/rustwtm/compare/v0.30.1...v0.30.2
[0.30.1]: https://github.com/rustwtm/rustwtm/compare/v0.30.0...v0.30.1
[0.30.0]: https://github.com/rustwtm/rustwtm/compare/v0.29.0...v0.30.0
[0.29.0]: https://github.com/rustwtm/rustwtm/compare/v0.28.0...v0.29.0
[0.28.0]: https://github.com/rustwtm/rustwtm/compare/v0.27.2...v0.28.0
[0.27.2]: https://github.com/rustwtm/rustwtm/compare/v0.27.1...v0.27.2
[0.27.1]: https://github.com/rustwtm/rustwtm/compare/v0.27.0...v0.27.1
[0.27.0]: https://github.com/rustwtm/rustwtm/compare/v0.26.2...v0.27.0
[0.20.2]: https://github.com/rustwtm/rustwtm/compare/v0.20.1...v0.20.2
[0.20.1]: https://github.com/rustwtm/rustwtm/compare/v0.20.0...v0.20.1
[0.20.0]: https://github.com/rustwtm/rustwtm/compare/v0.19.0...v0.20.0
[0.19.0]: https://github.com/rustwtm/rustwtm/compare/v0.18.1...v0.19.0
[0.18.1]: https://github.com/rustwtm/rustwtm/compare/v0.18.0...v0.18.1
[0.18.0]: https://github.com/rustwtm/rustwtm/compare/v0.17.0...v0.18.0
[0.17.0]: https://github.com/rustwtm/rustwtm/compare/v0.15.0...v0.17.0
[0.15.0]: https://github.com/rustwtm/rustwtm/compare/v0.14.0...v0.15.0
[0.14.0]: https://github.com/rustwtm/rustwtm/compare/v0.13.1...v0.14.0
[0.13.1]: https://github.com/rustwtm/rustwtm/compare/v0.13.0...v0.13.1
[0.13.0]: https://github.com/rustwtm/rustwtm/compare/v0.12.0...v0.13.0
[0.12.0]: https://github.com/rustwtm/rustwtm/compare/v0.11.0...v0.12.0
[0.11.0]: https://github.com/rustwtm/rustwtm/compare/v0.10.0...v0.11.0
[0.10.0]: https://github.com/rustwtm/rustwtm/compare/v0.9.0...v0.10.0
[0.9.0]: https://github.com/rustwtm/rustwtm/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/rustwtm/rustwtm/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/rustwtm/rustwtm/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/rustwtm/rustwtm/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/rustwtm/rustwtm/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/rustwtm/rustwtm/compare/v0.3.1...v0.4.0
[0.3.1]: https://github.com/rustwtm/rustwtm/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/rustwtm/rustwtm/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/rustwtm/rustwtm/compare/v0.1.1...v0.2.0
[0.1.1]: https://github.com/rustwtm/rustwtm/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/rustwtm/rustwtm/releases/tag/v0.1.0
