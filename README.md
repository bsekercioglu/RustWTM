<p align="center">
  <img src="assets/logo.svg" width="112" height="112" alt="RustWTM">
</p>

<h1 align="center">RustWTM</h1>

<p align="center"><b>A task manager for Windows that also shows what happened, and keeps your PC responsive.</b></p>

<p align="center">
  <a href="https://github.com/rustwtm/rustwtm/releases/latest"><img src="https://img.shields.io/github/v/release/rustwtm/rustwtm" alt="Latest release"></a>
  <a href="https://github.com/rustwtm/rustwtm/releases"><img src="https://img.shields.io/github/downloads/rustwtm/rustwtm/total" alt="Downloads"></a>
  <a href="https://github.com/rustwtm/rustwtm/actions/workflows/ci.yml"><img src="https://github.com/rustwtm/rustwtm/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="MIT"></a>
</p>

<p align="center">
  <a href="https://github.com/rustwtm/rustwtm/releases/latest"><b>Download</b></a> ·
  <a href="https://rustwtm.com">Website</a> ·
  <a href="CHANGELOG.md">Changelog</a> ·
  <a href="docs/screenshots.md">Screenshots</a>
</p>

![RustWTM overview: CPU, memory, GPU, disk and network, with the busiest apps below](screenshots/overview.png)

See what your PC is doing now, go back to the moment it slowed down, and find
which program holds a file or a port. If you want, RustWTM can also limit the
programs that slow you down; until you turn that on, it only watches.

Free, open source and written in Rust. No ads and no usage telemetry.

## Features

<table>
<tr>
<td width="50%" valign="top"><a href="docs/media/processes.webp"><img src="docs/media/processes.webp" alt="List, tree or grouped by app. Search by name, PID, path or command line, then inspect threads, handles, modules and wait chains."></a><br><b>Processes</b><br>List, tree or grouped by app. Search by name, PID, path or command line, then inspect threads, handles, modules and wait chains.</td>
<td width="50%" valign="top"><a href="docs/media/incidents.webp"><img src="docs/media/incidents.webp" alt="Click a moment on the graph to see which programs were busy then. The RustWTM service keeps up to 7 days."></a><br><b>Go back in time</b><br>Click a moment on the graph to see which programs were busy then. The RustWTM service keeps up to 7 days.</td>
</tr>
<tr>
<td width="50%" valign="top"><a href="docs/media/file-owners.webp"><img src="docs/media/file-owners.webp" alt="Drop a file or folder on the window to list the programs that hold it."></a><br><b>What is using this file?</b><br>Drop a file or folder on the window to list the programs that hold it.</td>
<td width="50%" valign="top"><a href="docs/media/ports.webp"><img src="docs/media/ports.webp" alt="Find the program behind a port, see who can reach it, and free it."></a><br><b>What is on port 3000?</b><br>Find the program behind a port, see who can reach it, and free it.</td>
</tr>
<tr>
<td width="50%" valign="top"><a href="docs/media/performance.webp"><img src="docs/media/performance.webp" alt="CPU by core, memory, GPU engines, each disk and network adapter, on one shared timeline."></a><br><b>Performance</b><br>CPU by core, memory, GPU engines, each disk and network adapter, on one shared timeline.</td>
<td width="50%" valign="top"><b>And also</b>

- [Limits per app](docs/configuration.md): CPU and memory budgets, and rules
- [Core placement](docs/core-placement.md) and [app power plans](docs/app-power.md)
- [Temperatures, fans and fan curves](docs/hardware.md) on supported hardware
- [Docker containers](docs/docker.md) with alerts
- [Startup, services, installed apps](docs/inventory-app-management.md), disk usage and cleanup
- Desktop monitor and number icons in the tray
- [Ctrl+Shift+Esc](docs/task-manager.md) can open RustWTM
- [Command line, MCP server for AI clients](docs/usage.md#cli) and [Telegram reports](docs/telegram.md)
- [27 languages](docs/localization.md)

</td>
</tr>
</table>

<sub>The clips show the real interface with made-up data.</sub>

## Compared with Windows Task Manager

| | RustWTM | Windows Task Manager |
|---|---|---|
| Past usage | Busiest programs at past moments, up to 7 days back; per-app history for 30 days by default | Graphs cover the last 60 seconds |
| File in use | Lists the programs holding a file or folder | — |
| Ports and connections | Lists them by program; closes IPv4 TCP connections | — |
| Disk health | SMART and NVMe health, where the disk reports it | — |
| CPU temperature | Yes, with the [PawnIO driver](docs/hardware.md) and supported hardware | — |
| Limits | CPU and memory budgets per app, rules, core placement | Priority, affinity and efficiency mode, by hand |
| Finding leaks | Reports apps whose memory, handles or threads keep growing | — |
| Comes with Windows | No, a separate download | Yes |

## Install

64-bit Windows 10 1809 or later, or Windows 11. Two ways, both from
[GitHub Releases](https://github.com/rustwtm/rustwtm/releases/latest):

- **MSI**: installs the app and the service that records history and applies
  limits. Asks for administrator approval.
- **ZIP**: extract it and open `rustwtm.exe`. Nothing is installed.

Releases are not code-signed yet, so Windows SmartScreen may warn you.
[Verify a download, use the install script, or uninstall](docs/installation.md).

## Get started

Open **RustWTM** from the Start Menu. Right-click a process to see available
actions. Review **Events** before turning on automation in **Settings**.
The optional [Ctrl+Shift+Esc integration](docs/task-manager.md) lets an
administrator choose RustWTM as the Windows Task Manager entry point.

```powershell
wtm list --sort mem -n 20
wtm ports --known
wtm sensors --json
wtm history --csv -o history.csv
wtm config show
```

The service reads `%ProgramData%\RustWTM\config.toml`. Save changes from an
elevated app or validate and apply them with `wtm config check` and
`wtm config apply`. [Configuration reference](docs/configuration.md)

## Architecture

| Crate | Purpose |
|---|---|
| `wtm-sys` | Safe Win32 and NT API wrappers, the workspace's only `unsafe` crate |
| `wtm-core` | Windows sampling, inspection, process controls and inventory |
| `wtm-policy` | Policy decisions, rule evaluation, settings and historical analysis |
| `wtm-ipc` | Local named-pipe protocol and client |
| `wtm-service` | Windows governor, executor, history and privileged request handlers |
| `wtm-ai` | Per-user AI provider settings, request construction and adapters |
| `wtm-gui` | egui desktop app (`rustwtm.exe`) |
| `wtm-cli` | CLI and local stdio MCP server (`wtm.exe`) |

The service runs as LocalSystem. Local pipe control requests require an
elevated administrator and process detail queries run with the caller's
rights. [Security policy and privilege boundaries](SECURITY.md)

## Development

```powershell
cargo build --locked --workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The toolchain is pinned in `rust-toolchain.toml`. For the optional hardware
helper, see the [build instructions](docs/hardware.md).

[Contributing](CONTRIBUTING.md) · [Roadmap](docs/product-roadmap.md) ·
[Release notes and reviews](CHANGELOG.md) · [Display settings](docs/display-preferences.md) ·
[Language support](docs/localization.md)

## License

[MIT](LICENSE). Maintained by [OXOGNET OÜ](https://oxog.net), Estonia.
See [MAINTAINERS.md](MAINTAINERS.md) for contact details.
