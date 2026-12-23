//! Programs that crashed or stopped responding, as Windows recorded them in
//! its Application log. Shown in Events, on the Performance charts and in
//! Recorded incidents. Read by the window itself, so it needs no service.

use std::sync::{Mutex, PoisonError, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use eframe::egui;
use wtm_ipc::EventLevel;

use crate::backend::Data;

const LOG: &str = "Application";
const QUERY: &str = "*[System[(Provider[@Name='Application Error'] and EventID=1000) \
     or (Provider[@Name='Application Hang'] and EventID=1002)]]";
/// As long as the longest range of Recorded incidents.
const KEPT_FOR: Duration = Duration::from_secs(7 * 24 * 3600);
/// A program that crashes in a loop must not fill memory or the lists.
const KEPT: usize = 200;
/// Old records are dropped this often when nothing new arrives.
const CHECK: Duration = Duration::from_secs(60);
/// Time before the log is opened again after a failure.
const RETRY: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Kind {
    Crash {
        /// The faulting module, and the exception code as Windows wrote it.
        cause: Option<(String, String)>,
    },
    Hang,
}

/// One program that crashed or was closed because it stopped responding.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Crash {
    pub unix_ms: u64,
    pub name: String,
    pub pid: Option<u32>,
    pub kind: Kind,
}

impl Crash {
    /// What happened, in the current language, without the program's name.
    pub fn text(&self) -> String {
        match &self.kind {
            Kind::Crash {
                cause: Some((module, code)),
            } => crate::i18n::format(
                "Crashed in {0} (exception {1})",
                &[module.clone(), code.clone()],
            ),
            Kind::Crash { cause: None } => crate::i18n::tr("Crashed").to_owned(),
            Kind::Hang => crate::i18n::tr("Stopped responding and was closed").to_owned(),
        }
    }

    pub fn level(&self) -> EventLevel {
        match self.kind {
            Kind::Crash { .. } => EventLevel::Error,
            Kind::Hang => EventLevel::Warn,
        }
    }
}

/// What the window knows of the log, oldest first.
#[derive(Debug, Default)]
pub struct Crashes {
    pub items: Vec<Crash>,
    /// Why the log cannot be read, while it cannot.
    pub error: Option<String>,
}

impl Crashes {
    fn add(&mut self, new: impl IntoIterator<Item = Crash>) {
        self.items.extend(new);
        self.items.sort_by_key(|c| c.unix_ms);
        let extra = self.items.len().saturating_sub(KEPT);
        self.items.drain(..extra);
    }

    fn forget_before(&mut self, unix_ms: u64) {
        self.items.retain(|c| c.unix_ms >= unix_ms);
    }
}

/// Follows the log on its own thread for as long as `data` is used.
pub fn follow(data: Weak<Mutex<Data>>, ctx: egui::Context) {
    let spare = data.clone();
    let spawned = std::thread::Builder::new()
        .name("crash-log".into())
        .spawn(move || {
            while data.strong_count() > 0 {
                if let Err(error) = read(&data, &ctx) {
                    update(&data, |c| c.error = Some(error.to_string()));
                    ctx.request_repaint();
                    std::thread::sleep(RETRY);
                }
            }
        });
    if let Err(error) = spawned {
        update(&spare, |c| c.error = Some(error.to_string()));
    }
}

/// Changes what the window knows, unless it is gone: `false` then.
fn update(data: &Weak<Mutex<Data>>, change: impl FnOnce(&mut Crashes)) -> bool {
    let Some(data) = data.upgrade() else {
        return false;
    };
    change(&mut data.lock().unwrap_or_else(PoisonError::into_inner).crashes);
    true
}

/// Reads the log until it fails or the window is gone.
fn read(data: &Weak<Mutex<Data>>, ctx: &egui::Context) -> wtm_sys::Result<()> {
    let log = wtm_sys::event_log::Subscription::open(LOG, QUERY)?;
    // The log is read again from its oldest record.
    if !update(data, |c| *c = Crashes::default()) {
        return Ok(());
    }
    loop {
        let oldest = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .saturating_sub(KEPT_FOR)
            .as_millis() as u64;
        while let Some(records) = log.next()? {
            let new: Vec<Crash> = records
                .iter()
                .filter_map(|xml| parse(xml))
                .filter(|c| c.unix_ms >= oldest)
                .collect();
            if new.is_empty() {
                continue;
            }
            if !update(data, |c| c.add(new)) {
                return Ok(());
            }
            ctx.request_repaint();
        }
        if !update(data, |c| c.forget_before(oldest)) {
            return Ok(());
        }
        log.wait(CHECK);
    }
}

/// One record of [`QUERY`], from the XML Windows renders. The fields are read
/// by position: only newer versions of Windows name them.
fn parse(xml: &str) -> Option<Crash> {
    let (system, rest) = xml.split_once("</System>")?;
    let time = attribute(system.split_once("<TimeCreated")?.1, "SystemTime")?;
    let unix_ms = chrono::DateTime::parse_from_rfc3339(&time)
        .ok()?
        .timestamp_millis();
    let id = system.split_once("<EventID")?.1;
    let id = id.split_once('>')?.1.split_once('<')?.0;
    let fields = fields(rest);
    let field = |i: usize| fields.get(i).map(|f| f.trim()).filter(|f| !f.is_empty());
    let (pid, kind) = match id.trim() {
        "1000" => {
            let cause = field(3).zip(field(6)).map(|(module, code)| {
                let digits = without_0x(code);
                (module.to_owned(), format!("0x{digits}"))
            });
            (field(8), Kind::Crash { cause })
        }
        "1002" => (field(2), Kind::Hang),
        _ => return None,
    };
    Some(Crash {
        unix_ms: u64::try_from(unix_ms).ok()?,
        name: field(0)?.to_owned(),
        pid: pid.and_then(|p| u32::from_str_radix(without_0x(p), 16).ok()),
        kind,
    })
}

fn without_0x(hex: &str) -> &str {
    hex.strip_prefix("0x")
        .or_else(|| hex.strip_prefix("0X"))
        .unwrap_or(hex)
}

/// The value of attribute `name` in the tag `text` starts in.
fn attribute(text: &str, name: &str) -> Option<String> {
    let tag = text.split_once('>')?.0;
    let value = tag.split_once(&format!("{name}="))?.1;
    let quote = value.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
    Some(value[1..].split_once(quote)?.0.to_owned())
}

/// The text of every `<Data>` element, in order; empty ones count.
fn fields(xml: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = xml;
    while let Some((_, after)) = rest.split_once("<Data") {
        let Some((tag, body)) = after.split_once('>') else {
            break;
        };
        if tag.ends_with('/') {
            found.push(String::new());
            rest = body;
        } else {
            let Some((value, after)) = body.split_once("</Data>") else {
                break;
            };
            found.push(unescape(value));
            rest = after;
        }
    }
    found
}

fn unescape(text: &str) -> String {
    // The ampersand last, so "&amp;lt;" stays "&lt;".
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(provider: &str, id: u32, data: &str) -> String {
        format!(
            "<Event xmlns='http://schemas.microsoft.com/win/2004/08/events/event'><System>\
             <Provider Name='{provider}'/><EventID Qualifiers='0'>{id}</EventID><Level>2</Level>\
             <TimeCreated SystemTime='2023-11-14T22:13:20.1234567Z'/>\
             <EventRecordID>9</EventRecordID><Channel>Application</Channel></System>\
             <EventData>{data}</EventData></Event>"
        )
    }

    #[test]
    fn reads_a_crash_with_and_without_field_names() {
        let expected = Crash {
            unix_ms: 1_700_000_000_123,
            name: "R&D tool.exe".into(),
            pid: Some(0x1a2c),
            kind: Kind::Crash {
                cause: Some(("ntdll.dll".into(), "0xc0000005".into())),
            },
        };
        let old = "<Data>R&amp;D tool.exe</Data><Data>1.0.0.0</Data><Data>5f000000</Data>\
                   <Data>ntdll.dll</Data><Data>10.0.19041.1</Data><Data>5e000000</Data>\
                   <Data>c0000005</Data><Data>000000000001</Data><Data>1a2c</Data>";
        assert_eq!(
            parse(&record("Application Error", 1000, old)).as_ref(),
            Some(&expected)
        );
        // Newer Windows names the fields; an empty one keeps its place.
        let new = "<Data Name='AppName'>R&amp;D tool.exe</Data><Data Name='AppVersion'/>\
                   <Data Name='AppTimeStamp'></Data><Data Name='ModuleName'>ntdll.dll</Data>\
                   <Data Name='ModuleVersion'>10</Data><Data Name='ModuleTimeStamp'>5e</Data>\
                   <Data Name='ExceptionCode'>0xc0000005</Data><Data Name='FaultingOffset'>1</Data>\
                   <Data Name='ProcessId'>0x1a2c</Data>";
        assert_eq!(
            parse(&record("Application Error", 1000, new)).as_ref(),
            Some(&expected)
        );
    }

    #[test]
    fn reads_a_hang_and_refuses_what_it_does_not_know() {
        let data = "<Data>editor.exe</Data><Data>1.0</Data><Data>4f98</Data><Data>01d</Data>";
        let hang = parse(&record("Application Hang", 1002, data)).unwrap();
        assert_eq!((hang.name.as_str(), hang.pid), ("editor.exe", Some(0x4f98)));
        assert_eq!(hang.kind, Kind::Hang);
        assert_eq!(parse(&record("Application Hang", 1003, data)), None);
        assert_eq!(parse(&record("Application Error", 1000, "")), None);
        for broken in ["", "<Event>", "<Event><System></System>", "<Data"] {
            assert_eq!(parse(broken), None, "{broken}");
        }
        // Without a module or PID the crash itself still counts.
        let bare = parse(&record("Application Error", 1000, "<Data>a.exe</Data>")).unwrap();
        assert_eq!((bare.pid, bare.kind), (None, Kind::Crash { cause: None }));
    }

    #[test]
    fn keeps_the_newest_in_order_and_forgets_old_ones() {
        let at = |unix_ms| Crash {
            unix_ms,
            name: "a.exe".into(),
            pid: None,
            kind: Kind::Hang,
        };
        let mut crashes = Crashes::default();
        crashes.add((0..KEPT as u64 + 5).rev().map(at));
        assert_eq!(crashes.items.len(), KEPT);
        assert_eq!(crashes.items[0].unix_ms, 5);
        crashes.forget_before(100);
        assert_eq!(crashes.items[0].unix_ms, 100);
    }
}
