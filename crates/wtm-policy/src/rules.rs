//! Per-process rules: match a process, optionally wait for a sustained
//! condition, then apply a list of actions once per process instance.
//!
//! A rule with `only` applies just while that holds: afterwards what it
//! changed is taken back, and it starts over the next time.
//!
//! A rule whose only action is `notify` is an alert: it changes nothing, can
//! measure all matching processes together, and tells again when the
//! condition returns after it was over for [`REARM`].

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use serde::Deserialize;
use wtm_core::control::ProcessRef;
use wtm_core::{ProcessInfo, protection_reason};

use crate::{Action, Decision, Key, Moment, Only, Source, glob_match};

/// How long an alert's condition must be over before it may tell again, so
/// a value going up and down around its limit does not keep notifying.
const REARM: Duration = Duration::from_secs(5 * 60);
/// Desktop notifications of one rule within [`REARM`]; further ones are only
/// logged, so a rule matching many processes cannot flood the desktop.
const DESKTOP_NOTIFICATIONS: usize = 3;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub name: String,
    #[serde(rename = "match")]
    pub matcher: Matcher,
    #[serde(default)]
    pub when: Option<Condition>,
    /// When the rule applies at all; always without it.
    #[serde(default)]
    pub only: Option<Only>,
    pub actions: Vec<Action>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Matcher {
    /// Image-name wildcard, e.g. `chrome.exe`, `xmrig*`.
    pub name: Option<String>,
    /// Full image-path wildcard, e.g. `C:\Games\*\*.exe`.
    pub path: Option<String>,
    /// Text the command line contains, or a wildcard for all of it.
    pub cmdline: Option<String>,
}

/// What a rule may need to know about a process beyond its snapshot entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Detail {
    Path,
    CommandLine,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Condition {
    /// Share of total machine CPU.
    pub cpu_above: Option<f32>,
    /// Private committed memory.
    pub memory_above_mb: Option<u64>,
    /// GPU utilization of the process's busiest engine.
    pub gpu_above: Option<f32>,
    /// How long all given thresholds must hold.
    pub for_secs: u64,
    /// Compare the sum over all matching processes, for apps that run as
    /// many processes (browsers). Only for alerts.
    pub total: bool,
}

impl Rule {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.matcher.name.is_none() && self.matcher.path.is_none() {
            return Err("match needs `name` and/or `path`".into());
        }
        if self.actions.is_empty() {
            return Err("actions must not be empty".into());
        }
        if self
            .actions
            .iter()
            .any(|a| matches!(a, Action::Kill | Action::Suspend))
            && let Some(name) = self.matcher.name.as_deref().map(str::trim)
        {
            if name == "*" {
                return Err(
                    "kill or suspend with `match.name = \"*\"` would hit every program".into(),
                );
            }
            if let Some(why) = wtm_core::automatic_end_blocked(name) {
                return Err(format!(
                    "{name} cannot be ended or suspended by a rule: {why}"
                ));
            }
        }
        // `*.exe`, `**` or a path of `*` hit every program as `*` does, unless
        // a command line or a narrower name or path picks some out.
        if self
            .actions
            .iter()
            .any(|a| matches!(a, Action::Kill | Action::Suspend))
            && crate::kill::unrestricted_cmdline(self.matcher.cmdline.as_deref())
            && self
                .matcher
                .name
                .as_deref()
                .is_none_or(|n| matches_every_program(n, &PROBE_NAMES))
            && self
                .matcher
                .path
                .as_deref()
                .is_none_or(|p| matches_every_program(p, &PROBE_PATHS))
        {
            return Err("kill or suspend with this match would hit every program".into());
        }
        if let Some(only) = &self.only {
            only.validate()?;
        }
        if let Some(c) = &self.when {
            if c.total && !self.is_alert() {
                return Err("when.total needs `notify` as the only action".into());
            }
            if c.cpu_above.is_none() && c.memory_above_mb.is_none() && c.gpu_above.is_none() {
                return Err("when needs `cpu_above`, `memory_above_mb` and/or `gpu_above`".into());
            }
            for (name, v) in [("cpu_above", c.cpu_above), ("gpu_above", c.gpu_above)] {
                if let Some(v) = v
                    && !(0.0..=100.0).contains(&v)
                {
                    return Err(format!("when.{name} must be within 0..=100"));
                }
            }
        }
        // A share of the CPU the process used when the rule fired: without a
        // CPU threshold that can be nothing (a process just started, or idle
        // for a moment), and the cap would all but freeze it.
        let relative = self
            .actions
            .iter()
            .any(|a| matches!(a, Action::CpuCapRelative(_)));
        match self.cpu_baseline() {
            None if relative => {
                return Err("cpu_cap_relative needs `when.cpu_above` in a rule".into());
            }
            // A 0% threshold is nothing to resolve against.
            Some(b) if relative && b <= 0.0 => {
                return Err("cpu_cap_relative needs `when.cpu_above` above 0".into());
            }
            _ => {}
        }
        self.actions.iter().try_for_each(Action::validate)
    }

    /// Whether the rule only tells the user and changes nothing.
    pub fn is_alert(&self) -> bool {
        !self.actions.is_empty() && self.actions.iter().all(|a| *a == Action::Notify)
    }

    fn over_limit(&self, who: &str, condition: &Condition, usage: &Usage) -> String {
        format!(
            "{who} is over the limit of rule '{}': {}",
            self.name,
            condition.describe(usage)
        )
    }

    /// The least CPU a process has when this rule fires on it.
    fn cpu_baseline(&self) -> Option<f32> {
        self.when.as_ref().and_then(|c| c.cpu_above)
    }
}

/// Unrelated programs: a pattern matching all of them matches any program.
pub(crate) const PROBE_NAMES: [&str; 3] = ["a.exe", "explorer.exe", "zq9-x_y.exe"];
const PROBE_PATHS: [&str; 3] = [r"C:\a.exe", r"C:\Windows\explorer.exe", r"D:\zq9\x_y.exe"];

/// Whether `pattern` matches every one of `probes`.
pub(crate) fn matches_every_program(pattern: &str, probes: &[&str]) -> bool {
    probes.iter().all(|p| glob_match(pattern, p))
}

impl Matcher {
    /// The image-name part, which needs nothing but the snapshot entry.
    pub(crate) fn name_matches(&self, p: &ProcessInfo) -> bool {
        self.name
            .as_deref()
            .is_none_or(|name| glob_match(name, &p.name))
    }

    /// The path and command-line parts; `i` is the process's index.
    pub(crate) fn details_match(
        &self,
        i: usize,
        p: &ProcessInfo,
        details: &mut Details<'_>,
    ) -> bool {
        if let Some(pattern) = &self.path
            && !details
                .get(i, p, Detail::Path)
                .is_some_and(|path| glob_match(pattern, path))
        {
            return false;
        }
        self.cmdline.as_deref().is_none_or(|pattern| {
            details
                .get(i, p, Detail::CommandLine)
                .is_some_and(|line| crate::text_matches(pattern, line))
        })
    }
}

/// Paths and command lines resolved during one evaluation, so several rules
/// looking at the same process ask (and allocate) only once.
pub(crate) struct Details<'a> {
    lookup: &'a mut dyn FnMut(&ProcessInfo, Detail) -> Option<String>,
    procs: usize,
    /// Per process: path, command line; `None` while not asked yet. Only
    /// allocated once some rule needs a detail.
    resolved: Vec<[Option<Option<String>>; 2]>,
}

impl<'a> Details<'a> {
    pub(crate) fn new(
        lookup: &'a mut dyn FnMut(&ProcessInfo, Detail) -> Option<String>,
        procs: usize,
    ) -> Self {
        Self {
            lookup,
            procs,
            resolved: Vec::new(),
        }
    }

    fn get(&mut self, i: usize, p: &ProcessInfo, d: Detail) -> Option<&str> {
        if self.resolved.is_empty() {
            self.resolved.resize(self.procs, [None, None]);
        }
        let slot = match d {
            Detail::Path => 0,
            Detail::CommandLine => 1,
        };
        self.resolved[i][slot]
            .get_or_insert_with(|| (self.lookup)(p, d))
            .as_deref()
    }
}

impl Condition {
    fn holds(&self, u: &Usage) -> bool {
        self.cpu_above.is_none_or(|c| u.cpu > c)
            && self
                .memory_above_mb
                .is_none_or(|mb| u.memory > mb.saturating_mul(1 << 20))
            && self.gpu_above.is_none_or(|g| u.gpu > g)
    }

    /// The measured values this condition looks at: "8.4 GiB, CPU 35%".
    fn describe(&self, u: &Usage) -> String {
        let mut parts = Vec::new();
        if self.memory_above_mb.is_some() {
            parts.push(wtm_core::format_bytes(u.memory as f64));
        }
        if self.cpu_above.is_some() {
            parts.push(format!("CPU {:.1}%", u.cpu));
        }
        if self.gpu_above.is_some() {
            parts.push(format!("GPU {:.1}%", u.gpu));
        }
        parts.join(", ")
    }
}

/// What conditions compare, of one process or summed over several.
#[derive(Debug, Clone, Copy, Default)]
struct Usage {
    cpu: f32,
    memory: u64,
    gpu: f32,
}

impl From<&ProcessInfo> for Usage {
    fn from(p: &ProcessInfo) -> Self {
        Self {
            cpu: p.cpu_percent,
            memory: p.private_bytes,
            gpu: p.gpu_percent,
        }
    }
}

impl Usage {
    /// Shares of the CPU and the GPU stay within 100%.
    fn add(&mut self, p: &ProcessInfo) {
        self.cpu = (self.cpu + p.cpu_percent).min(100.0);
        self.memory = self.memory.saturating_add(p.private_bytes);
        self.gpu = (self.gpu + p.gpu_percent).min(100.0);
    }
}

#[derive(Debug, Default)]
struct RuleState {
    since: Option<Instant>,
    fired: bool,
    /// What it applied and can take back.
    applied: Vec<Action>,
    /// Since when a fired alert's condition is over.
    over_since: Option<Instant>,
}

impl RuleState {
    /// Follows a condition; `true` once it has held for `wait`.
    fn holding(&mut self, now: Instant, holds: bool, wait: Duration) -> bool {
        if !holds {
            self.since = None;
            return false;
        }
        now - *self.since.get_or_insert(now) >= wait
    }

    /// Lets a fired alert fire again once its condition was over for long
    /// enough.
    fn rearm(&mut self, now: Instant, holds: bool) {
        if holds {
            self.over_since = None;
        } else if now - *self.over_since.get_or_insert(now) >= REARM {
            *self = Self::default();
        }
    }
}

#[derive(Debug, Default)]
pub struct RuleEngine {
    rules: Vec<Rule>,
    state: HashMap<(usize, Key), RuleState>,
    /// Rules with `only` wait until the caller has said what time it is.
    moment: Option<Moment>,
    /// Alerts on the sum of all matching processes, by rule.
    totals: HashMap<usize, RuleState>,
    /// When each rule last showed desktop notifications.
    shown: HashMap<usize, VecDeque<Instant>>,
}

impl RuleEngine {
    pub fn new(rules: Vec<Rule>) -> Self {
        Self {
            rules,
            ..Self::default()
        }
    }

    /// The time and power source that rules with `only` go by from now on.
    pub fn set_moment(&mut self, moment: Moment) {
        self.moment = Some(moment);
    }

    fn applies(rule: &Rule, moment: Option<&Moment>) -> bool {
        rule.only
            .as_ref()
            .is_none_or(|only| moment.is_some_and(|m| only.holds(m)))
    }

    /// Takes back what rules that no longer apply did to running processes,
    /// and forgets it, so they act again the next time they apply.
    fn pause(&mut self, procs: &[ProcessInfo]) -> Vec<Decision> {
        let mut out = Vec::new();
        if self.rules.iter().all(|r| r.only.is_none()) {
            return out;
        }
        let applies: Vec<bool> = self
            .rules
            .iter()
            .map(|r| Self::applies(r, self.moment.as_ref()))
            .collect();
        self.totals.retain(|idx, _| applies[*idx]);
        // Per process, the first rule that let go of it.
        let mut released: HashMap<Key, usize> = HashMap::new();
        self.state.retain(|(idx, key), state| {
            if !applies[*idx] && !state.applied.is_empty() {
                let first = released.entry(*key).or_insert(*idx);
                *first = (*first).min(*idx);
            }
            applies[*idx]
        });
        if released.is_empty() {
            return out;
        }
        for p in procs {
            let key = (p.pid, p.create_time);
            let Some(&idx) = released.get(&key) else {
                continue;
            };
            let target = ProcessRef::from(p);
            out.push(Decision::Restore {
                source: Source::Rule,
                target: target.clone(),
                reason: format!("rule '{}' is not active now", self.rules[idx].name),
            });
            // That took back every rule's changes: the others' are put back.
            for (idx, rule) in self.rules.iter().enumerate() {
                if let Some(state) = self.state.get(&(idx, key)) {
                    out.extend(state.applied.iter().map(|a| Decision::Apply {
                        source: Source::Rule,
                        target: target.clone(),
                        action: *a,
                        reason: format!("rule '{}'", rule.name),
                    }));
                }
            }
        }
        out
    }

    /// Replaces the rules; state is reset because rule indices change.
    pub fn set_rules(&mut self, rules: Vec<Rule>) {
        if rules != self.rules {
            self.rules = rules;
            self.state.clear();
            self.totals.clear();
            self.shown.clear();
        }
    }

    /// `lookup` resolves a process's image path or command line; it is only
    /// called for rules that match on them, so callers can resolve lazily
    /// and cache.
    pub fn tick(
        &mut self,
        now: Instant,
        procs: &[ProcessInfo],
        lookup: &mut dyn FnMut(&ProcessInfo, Detail) -> Option<String>,
    ) -> Vec<Decision> {
        let mut out = self.pause(procs);
        out.extend(self.evaluate(now, procs, lookup, false));
        if !self.state.is_empty() {
            let live: HashSet<Key> = procs.iter().map(|p| (p.pid, p.create_time)).collect();
            self.state.retain(|(_, key), _| live.contains(key));
        }
        out
    }

    /// Fast path for processes that just started: evaluates only rules
    /// without a `when` condition (those need no usage history), so e.g. a
    /// `kill` rule acts within milliseconds instead of at the next tick.
    /// `procs` may be a partial list; no state is pruned.
    pub fn on_started(
        &mut self,
        now: Instant,
        procs: &[ProcessInfo],
        lookup: &mut dyn FnMut(&ProcessInfo, Detail) -> Option<String>,
    ) -> Vec<Decision> {
        self.evaluate(now, procs, lookup, true)
    }

    fn evaluate(
        &mut self,
        now: Instant,
        procs: &[ProcessInfo],
        lookup: &mut dyn FnMut(&ProcessInfo, Detail) -> Option<String>,
        unconditional_only: bool,
    ) -> Vec<Decision> {
        let mut out = Vec::new();
        if self.rules.is_empty() {
            return out;
        }
        // Once per process, not once per rule and process.
        let protected: Vec<bool> = procs
            .iter()
            .map(|p| protection_reason(p.pid, &p.name).is_some())
            .collect();
        let mut details = Details {
            lookup,
            procs: procs.len(),
            resolved: Vec::new(),
        };
        for (idx, rule) in self.rules.iter().enumerate() {
            if unconditional_only && rule.when.is_some() {
                continue;
            }
            if !Self::applies(rule, self.moment.as_ref()) {
                continue;
            }
            let wait = Duration::from_secs(rule.when.as_ref().map_or(0, |c| c.for_secs));
            let alert = rule.is_alert();
            let mut notify = |target: &ProcessInfo, processes, message| {
                let shown = self.shown.entry(idx).or_default();
                while shown.front().is_some_and(|at| now - *at >= REARM) {
                    shown.pop_front();
                }
                let desktop = shown.len() < DESKTOP_NOTIFICATIONS;
                if desktop {
                    shown.push_back(now);
                }
                Decision::Notify {
                    target: ProcessRef::from(target),
                    processes,
                    message,
                    desktop,
                }
            };
            if let Some(condition) = rule.when.as_ref().filter(|c| c.total) {
                let mut usage = Usage::default();
                let mut members: Vec<&ProcessInfo> = Vec::new();
                for (i, (p, &protected)) in procs.iter().zip(&protected).enumerate() {
                    if !protected
                        && rule.matcher.name_matches(p)
                        && rule.matcher.details_match(i, p, &mut details)
                    {
                        usage.add(p);
                        members.push(p);
                    }
                }
                let state = self.totals.entry(idx).or_default();
                let holds = condition.holds(&usage);
                if state.fired {
                    state.rearm(now, holds);
                } else if state.holding(now, holds, wait)
                    && let Some(largest) = members.iter().max_by_key(|p| p.private_bytes)
                {
                    state.fired = true;
                    out.push(notify(
                        largest,
                        members.len(),
                        match members.len() {
                            1 => rule.over_limit(&largest.name, condition, &usage),
                            n => rule.over_limit(
                                &format!("{} ({n} processes)", largest.name),
                                condition,
                                &usage,
                            ),
                        },
                    ));
                }
                continue;
            }
            for (i, (p, &protected)) in procs.iter().zip(&protected).enumerate() {
                if protected || !rule.matcher.name_matches(p) {
                    continue;
                }
                let key = (idx, (p.pid, p.create_time));
                let usage = Usage::from(p);
                let holds = rule.when.as_ref().is_none_or(|c| c.holds(&usage));
                if let Some(state) = self.state.get_mut(&key).filter(|s| s.fired) {
                    if alert {
                        state.rearm(now, holds);
                    }
                    continue;
                }
                if !rule.matcher.details_match(i, p, &mut details) {
                    continue;
                }
                // State is only kept for processes a rule matches, not for
                // every rule and process pair.
                let state = self.state.entry(key).or_default();
                if !state.holding(now, holds, wait) {
                    continue;
                }
                state.fired = true;
                let target = ProcessRef::from(p);
                let baseline = p.cpu_percent.max(rule.cpu_baseline().unwrap_or(0.0));
                for a in &rule.actions {
                    if *a == Action::Notify {
                        let message = match &rule.when {
                            Some(c) => rule.over_limit(&p.name, c, &usage),
                            None => format!("{} is running (rule '{}')", p.name, rule.name),
                        };
                        out.push(notify(p, 1, message));
                        continue;
                    }
                    let action = a.resolve(baseline);
                    // Ending a program and trimming its memory cannot be undone.
                    if !matches!(action, Action::Kill | Action::TrimMemory) {
                        state.applied.push(action);
                    }
                    out.push(Decision::Apply {
                        source: Source::Rule,
                        target: target.clone(),
                        action,
                        reason: format!("rule '{}'", rule.name),
                    });
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(pid: u32, name: &str, cpu: f32, mem_mb: u64) -> ProcessInfo {
        ProcessInfo {
            io: Default::default(),
            cycle_percent: 0.0,
            pid,
            parent_pid: 1,
            name: name.into(),
            cpu_percent: cpu,
            cpu_time: Duration::ZERO,
            working_set: 0,
            private_working_set: 0,
            private_bytes: mem_mb << 20,
            thread_count: 1,
            handle_count: 1,
            session_id: 1,
            base_priority: 8,
            gpu_percent: 0.0,
            gpu_memory: 0,
            io_read_rate: 0.0,
            io_write_rate: 0.0,
            net_rx_rate: 0.0,
            net_tx_rate: 0.0,
            suspended: false,
            create_time: i64::from(pid) * 10,
            memory: Default::default(),
            gpu_detail: Default::default(),
        }
    }

    fn rule(name: Option<&str>, path: Option<&str>, when: Option<Condition>) -> Rule {
        Rule {
            name: "test".into(),
            matcher: Matcher {
                name: name.map(Into::into),
                path: path.map(Into::into),
                cmdline: None,
            },
            when,
            only: None,
            actions: vec![Action::EcoQos, Action::CpuCap(50.0)],
        }
    }

    fn no_path(_: &ProcessInfo, _: Detail) -> Option<String> {
        None
    }

    /// "Tell me when Chrome stays above 8 GB for ten minutes."
    fn chrome_alert(total: bool) -> Rule {
        Rule {
            actions: vec![Action::Notify],
            ..rule(
                Some("chrome.exe"),
                None,
                Some(Condition {
                    memory_above_mb: Some(8192),
                    for_secs: 600,
                    total,
                    ..Default::default()
                }),
            )
        }
    }

    /// The messages, and whether each is shown on the desktop.
    fn told(decisions: &[Decision]) -> Vec<(&str, bool)> {
        decisions
            .iter()
            .map(|d| match d {
                Decision::Notify {
                    message, desktop, ..
                } => (message.as_str(), *desktop),
                other => panic!("an alert only notifies: {other:?}"),
            })
            .collect()
    }

    #[test]
    fn an_alert_on_the_total_tells_once_and_again_after_it_was_over() {
        let r = chrome_alert(true);
        assert!(r.validate().is_ok() && r.is_alert());
        let mut e = RuleEngine::new(vec![r]);
        let t0 = Instant::now();
        let at = |s| t0 + Duration::from_secs(s);
        // No process is above the limit by itself.
        let chrome = |each| {
            vec![
                proc(10, "chrome.exe", 1.0, each),
                proc(11, "chrome.exe", 1.0, each + 1024),
                proc(12, "other.exe", 1.0, 90_000),
            ]
        };
        let (over, under) = (chrome(4096), chrome(1024));
        assert!(e.tick(at(0), &over, &mut no_path).is_empty());
        assert!(e.tick(at(599), &over, &mut no_path).is_empty());
        let d = e.tick(at(600), &over, &mut no_path);
        assert_eq!(
            told(&d),
            [(
                "chrome.exe (2 processes) is over the limit of rule 'test': 9.0 GiB",
                true
            )]
        );
        assert!(matches!(&d[0], Decision::Notify { processes: 2, target, .. } if target.pid == 11));
        assert!(
            e.tick(at(5000), &over, &mut no_path).is_empty(),
            "told once"
        );
        // A short dip does not make it tell again.
        assert!(e.tick(at(5001), &under, &mut no_path).is_empty());
        assert!(e.tick(at(5100), &over, &mut no_path).is_empty());
        assert!(e.tick(at(5800), &over, &mut no_path).is_empty());
        // Over for five minutes, also by Chrome being closed.
        assert!(e.tick(at(6000), &under, &mut no_path).is_empty());
        assert!(e.tick(at(6300), &[], &mut no_path).is_empty());
        assert!(e.tick(at(6400), &over, &mut no_path).is_empty());
        // One process left: named as any single process.
        let one = [proc(10, "chrome.exe", 1.0, 9216)];
        assert_eq!(
            told(&e.tick(at(7000), &one, &mut no_path)),
            [("chrome.exe is over the limit of rule 'test': 9.0 GiB", true)]
        );
    }

    #[test]
    fn an_alert_per_process_tells_again_and_other_rules_do_not() {
        let mut act = chrome_alert(false);
        act.actions = vec![Action::EcoQos];
        let mut e = RuleEngine::new(vec![chrome_alert(false), act]);
        let t0 = Instant::now();
        let at = |s| t0 + Duration::from_secs(s);
        let over = [proc(10, "chrome.exe", 1.0, 9216)];
        let under = [proc(10, "chrome.exe", 1.0, 1024)];
        assert!(e.tick(at(0), &over, &mut no_path).is_empty());
        let d = e.tick(at(600), &over, &mut no_path);
        assert_eq!(d.len(), 2);
        assert_eq!(
            told(&d[..1]),
            [("chrome.exe is over the limit of rule 'test': 9.0 GiB", true)]
        );
        assert!(e.tick(at(700), &under, &mut no_path).is_empty());
        assert!(e.tick(at(1000), &under, &mut no_path).is_empty());
        assert!(e.tick(at(1001), &over, &mut no_path).is_empty());
        assert_eq!(told(&e.tick(at(1601), &over, &mut no_path)).len(), 1);
    }

    #[test]
    fn many_matches_do_not_flood_the_desktop() {
        let mut r = rule(Some("a.exe"), None, None);
        r.actions = vec![Action::Notify];
        let mut e = RuleEngine::new(vec![r]);
        let t0 = Instant::now();
        let started = |pids: std::ops::Range<u32>| -> Vec<ProcessInfo> {
            pids.map(|pid| proc(pid, "a.exe", 0.0, 0)).collect()
        };
        let d = e.on_started(t0, &started(10..15), &mut no_path);
        let told = told(&d);
        assert_eq!(told[0], ("a.exe is running (rule 'test')", true));
        assert_eq!(told.iter().filter(|(_, desktop)| *desktop).count(), 3);
        assert_eq!(told.len(), 5, "the others are still logged");
        let later = |s, pid| {
            let now = t0 + Duration::from_secs(s);
            (now, started(pid..pid + 1))
        };
        let mut desktop = |(now, procs): (Instant, Vec<ProcessInfo>)| {
            let d = e.on_started(now, &procs, &mut no_path);
            matches!(d[..], [Decision::Notify { desktop: true, .. }])
        };
        assert!(!desktop(later(299, 20)));
        assert!(desktop(later(300, 21)));
    }

    #[test]
    fn notify_and_total_are_only_accepted_where_they_work() {
        let parse = crate::Config::from_toml;
        let alert = |actions: &str| {
            parse(&format!(
                "[[rule]]\nname = \"r\"\nmatch = {{ name = \"chrome.exe\" }}\n\
                 when = {{ memory_above_mb = 8192, for_secs = 600, total = true }}\n\
                 actions = [{actions}]\n"
            ))
        };
        assert_eq!(
            alert("\"notify\"").unwrap().rules[0].actions,
            [Action::Notify]
        );
        for actions in ["\"kill\"", "\"notify\", \"eco_qos\""] {
            let e = alert(actions).unwrap_err().to_string();
            assert!(e.contains("when.total needs `notify`"), "{e}");
        }
        for text in [
            "[governor]\nladder = [\"notify\"]\n",
            "[insights]\ngrowth_actions = [\"notify\"]\n",
            "[game_mode]\nactions = [\"notify\"]\n",
        ] {
            let e = parse(text).unwrap_err().to_string();
            assert!(e.contains("notify is only supported in rules"), "{e}");
        }
        // The rule editor writes both back.
        let text = crate::rule_editor::set("", &chrome_alert(true)).unwrap();
        assert_eq!(parse(&text).unwrap().rules, [chrome_alert(true)]);
    }

    fn moment(clock: &str, on_battery: bool) -> Moment {
        Moment {
            minute: crate::parse_clock(clock).unwrap(),
            day: crate::Day::Mon,
            on_battery: Some(on_battery),
        }
    }

    /// Each decision as "apply eco_qos" or "restore".
    fn steps(decisions: &[Decision]) -> Vec<String> {
        decisions
            .iter()
            .map(|d| match d {
                Decision::Apply { action, .. } => format!("apply {action}"),
                _ => "restore".to_owned(),
            })
            .collect()
    }

    #[test]
    fn a_battery_rule_acts_on_battery_and_takes_it_back_when_plugged_in() {
        let mut saver = rule(
            Some("a.exe"),
            None,
            Some(Condition {
                cpu_above: Some(10.0),
                for_secs: 5,
                ..Default::default()
            }),
        );
        saver.only = Some(Only {
            power: Some(crate::PowerIs::Battery),
            ..Default::default()
        });
        assert!(saver.validate().is_ok());
        let mut e = RuleEngine::new(vec![saver]);
        let t0 = Instant::now();
        let at = |s| t0 + Duration::from_secs(s);
        let procs = [proc(10, "a.exe", 50.0, 0)];
        // The power source is not known yet.
        assert!(e.tick(at(0), &procs, &mut no_path).is_empty());
        e.set_moment(moment("12:00", false));
        assert!(e.tick(at(10), &procs, &mut no_path).is_empty());
        // `for_secs` counts from being unplugged.
        e.set_moment(moment("12:00", true));
        assert!(e.tick(at(20), &procs, &mut no_path).is_empty());
        assert_eq!(e.tick(at(25), &procs, &mut no_path).len(), 2);
        assert!(e.tick(at(30), &procs, &mut no_path).is_empty());
        e.set_moment(moment("12:00", false));
        let d = e.tick(at(40), &procs, &mut no_path);
        assert_eq!(steps(&d), ["restore"]);
        assert!(
            matches!(&d[0], Decision::Restore { source: Source::Rule, reason, .. }
            if reason == "rule 'test' is not active now")
        );
        assert!(e.tick(at(41), &procs, &mut no_path).is_empty());
        // Unplugged again: it acts again.
        e.set_moment(moment("12:00", true));
        assert!(e.tick(at(50), &procs, &mut no_path).is_empty());
        assert_eq!(e.tick(at(55), &procs, &mut no_path).len(), 2);
    }

    #[test]
    fn a_rule_that_lets_go_leaves_what_other_rules_applied() {
        let mut hours = rule(Some("a.exe"), None, None);
        hours.only = Some(Only {
            hours: Some(crate::Hours::try_from("09:00-18:00".to_owned()).unwrap()),
            ..Default::default()
        });
        let mut always = rule(Some("a.exe"), None, None);
        always.actions = vec![Action::TrimMemory, Action::CpuCap(20.0)];
        let mut e = RuleEngine::new(vec![hours, always]);
        let now = Instant::now();
        let procs = [proc(10, "a.exe", 0.0, 0)];
        e.set_moment(moment("17:59", false));
        assert_eq!(e.tick(now, &procs, &mut no_path).len(), 4);
        e.set_moment(moment("18:00", false));
        let d = e.tick(now, &procs, &mut no_path);
        // The trim was done once and is not repeated.
        assert_eq!(
            steps(&d),
            [
                "restore".to_owned(),
                format!("apply {}", Action::CpuCap(20.0))
            ]
        );
        // A program that starts now is left to the other rule.
        let started = [proc(11, "a.exe", 0.0, 0)];
        assert_eq!(e.on_started(now, &started, &mut no_path).len(), 2);
    }

    #[test]
    fn a_rule_that_only_ends_programs_has_nothing_to_take_back() {
        let mut r = rule(Some("a.exe"), None, None);
        r.actions = vec![Action::Kill];
        r.only = Some(Only {
            power: Some(crate::PowerIs::Battery),
            ..Default::default()
        });
        let mut e = RuleEngine::new(vec![r]);
        let now = Instant::now();
        let procs = [proc(10, "a.exe", 0.0, 0)];
        e.set_moment(moment("12:00", true));
        assert_eq!(e.tick(now, &procs, &mut no_path).len(), 1);
        e.set_moment(moment("12:00", false));
        assert!(e.tick(now, &procs, &mut no_path).is_empty());
        assert!(e.state.is_empty());
    }

    #[test]
    fn an_alert_with_hours_is_silent_outside_them_and_starts_over() {
        for total in [true, false] {
            let mut r = chrome_alert(total);
            r.only = Some(Only {
                hours: Some(crate::Hours::try_from("09:00-18:00".to_owned()).unwrap()),
                ..Default::default()
            });
            let mut e = RuleEngine::new(vec![r]);
            let t0 = Instant::now();
            let at = |s| t0 + Duration::from_secs(s);
            let over = [proc(10, "chrome.exe", 1.0, 9216)];
            e.set_moment(moment("17:00", false));
            assert!(e.tick(at(0), &over, &mut no_path).is_empty());
            assert_eq!(told(&e.tick(at(600), &over, &mut no_path)).len(), 1);
            // It changed nothing, so there is nothing to take back.
            e.set_moment(moment("18:00", false));
            assert!(e.tick(at(4200), &over, &mut no_path).is_empty());
            // The next day the time above the limit counts from the start.
            e.set_moment(moment("09:00", false));
            assert!(e.tick(at(58_200), &over, &mut no_path).is_empty());
            assert!(e.tick(at(58_799), &over, &mut no_path).is_empty());
            assert_eq!(told(&e.tick(at(58_800), &over, &mut no_path)).len(), 1);
        }
    }

    #[test]
    fn matches_on_the_command_line() {
        let mut r = rule(Some("node.exe"), None, None);
        r.matcher.cmdline = Some("vitest".into());
        let mut e = RuleEngine::new(vec![r]);
        let procs = [proc(10, "node.exe", 1.0, 0), proc(11, "node.exe", 1.0, 0)];
        let mut asked = Vec::new();
        let mut lookup = |p: &ProcessInfo, d: Detail| {
            asked.push((p.pid, d));
            (p.pid == 10).then(|| "node node_modules/vitest/vitest.mjs".to_owned())
        };
        let d = e.tick(Instant::now(), &procs, &mut lookup);
        assert!(d.iter().all(|d| d.target().pid == 10) && d.len() == 2);
        assert_eq!(
            asked,
            [(10, Detail::CommandLine), (11, Detail::CommandLine)]
        );
        // A command line alone is not enough to pick processes.
        let mut only = rule(None, None, None);
        only.matcher.cmdline = Some("x".into());
        assert!(only.validate().is_err());
    }

    #[test]
    fn fires_once_after_sustained_condition() {
        let cond = Condition {
            cpu_above: Some(10.0),
            for_secs: 5,
            ..Default::default()
        };
        let mut r = rule(Some("hog*"), None, Some(cond));
        r.actions[1] = Action::CpuCapRelative(0.5);
        assert!(r.validate().is_ok());
        let mut e = RuleEngine::new(vec![r]);
        let t0 = Instant::now();
        let at = |s| t0 + Duration::from_secs(s);
        let procs = |cpu| vec![proc(10, "hog.exe", cpu, 0), proc(11, "other.exe", 90.0, 0)];

        assert!(e.tick(at(0), &procs(20.0), &mut no_path).is_empty());
        // Condition broken: timer restarts.
        assert!(e.tick(at(3), &procs(5.0), &mut no_path).is_empty());
        assert!(e.tick(at(4), &procs(20.0), &mut no_path).is_empty());
        let d = e.tick(at(9), &procs(20.0), &mut no_path);
        assert_eq!(d.len(), 2);
        assert!(matches!(
            &d[1],
            Decision::Apply { action: Action::CpuCap(c), .. } if *c == 10.0
        ));
        // Already fired for this instance.
        assert!(e.tick(at(20), &procs(20.0), &mut no_path).is_empty());
    }

    #[test]
    fn unconditional_rule_and_memory_condition() {
        let mut e = RuleEngine::new(vec![
            rule(Some("a.exe"), None, None),
            rule(
                Some("b.exe"),
                None,
                Some(Condition {
                    memory_above_mb: Some(100),
                    ..Default::default()
                }),
            ),
        ]);
        let now = Instant::now();
        let procs = [
            proc(1, "A.EXE", 0.0, 0),
            proc(2, "b.exe", 0.0, 50),
            proc(3, "b.exe", 0.0, 200),
        ];
        let pids: Vec<u32> = e
            .tick(now, &procs, &mut no_path)
            .iter()
            .map(|d| d.target().pid)
            .collect();
        assert_eq!(pids, [1, 1, 3, 3]);
    }

    #[test]
    fn path_rules_resolve_lazily_and_skip_protected() {
        let mut e = RuleEngine::new(vec![rule(None, Some("c:\\bad\\*"), None)]);
        let mut calls = 0;
        let mut path_of = |p: &ProcessInfo, _: Detail| {
            calls += 1;
            Some(format!("C:\\bad\\{}", p.name))
        };
        let procs = [proc(10, "x.exe", 0.0, 0), proc(4, "System", 0.0, 0)];
        let d = e.tick(Instant::now(), &procs, &mut path_of);
        assert_eq!(d.len(), 2);
        assert_eq!(calls, 1, "protected processes are never resolved");
    }

    #[test]
    fn new_instance_with_reused_pid_fires_again() {
        let mut e = RuleEngine::new(vec![rule(Some("a.exe"), None, None)]);
        let now = Instant::now();
        let first = proc(10, "a.exe", 0.0, 0);
        assert_eq!(
            e.tick(now, std::slice::from_ref(&first), &mut no_path)
                .len(),
            2
        );
        let mut second = first.clone();
        second.create_time += 1;
        assert_eq!(e.tick(now, &[second], &mut no_path).len(), 2);
    }

    #[test]
    fn on_started_fires_unconditional_rules_only_and_once() {
        let cond = Condition {
            cpu_above: Some(0.0),
            ..Default::default()
        };
        let mut e = RuleEngine::new(vec![
            rule(Some("a.exe"), None, None),
            rule(Some("a.exe"), None, Some(cond)),
        ]);
        let now = Instant::now();
        let started = [proc(10, "a.exe", 5.0, 0)];
        let d = e.on_started(now, &started, &mut no_path);
        assert_eq!(d.len(), 2, "only the unconditional rule's two actions");

        // The next full tick must not fire the unconditional rule again, but
        // evaluates the conditional one.
        let others = [proc(10, "a.exe", 5.0, 0), proc(11, "b.exe", 0.0, 0)];
        assert_eq!(e.tick(now, &others, &mut no_path).len(), 2);
        assert!(e.tick(now, &others, &mut no_path).is_empty());
    }

    #[test]
    fn relative_caps_need_a_cpu_threshold_and_never_fall_below_it() {
        let mut r = rule(Some("a.exe"), None, None);
        r.actions = vec![Action::CpuCapRelative(0.5)];
        assert_eq!(
            r.validate().unwrap_err(),
            "cpu_cap_relative needs `when.cpu_above` in a rule"
        );
        r.when = Some(Condition {
            memory_above_mb: Some(1),
            ..Default::default()
        });
        assert!(r.validate().is_err(), "memory alone is no CPU baseline");
        r.when = Some(Condition {
            cpu_above: Some(40.0),
            ..Default::default()
        });
        assert!(r.validate().is_ok());
        assert_eq!(r.cpu_baseline(), Some(40.0));
    }

    #[test]
    fn rules_never_end_everything_or_service_hosts() {
        for (name, action) in [
            ("*", Action::Kill),
            ("svchost.exe", Action::Suspend),
            ("wtm-service.exe", Action::Kill),
        ] {
            let r = Rule {
                actions: vec![action],
                ..rule(Some(name), None, None)
            };
            assert!(r.validate().is_err(), "{name}");
        }
        // Throttling them stays possible.
        assert!(rule(Some("*"), None, None).validate().is_ok());
    }

    #[test]
    fn validate_rejects_empty_condition() {
        let r = rule(Some("a.exe"), None, Some(Condition::default()));
        assert_eq!(
            r.validate().unwrap_err(),
            "when needs `cpu_above`, `memory_above_mb` and/or `gpu_above`"
        );
        let mem_only = Condition {
            memory_above_mb: Some(1),
            ..Default::default()
        };
        assert!(rule(Some("a.exe"), None, Some(mem_only)).validate().is_ok());
    }

    #[test]
    fn keeps_state_only_for_matches_and_resolves_details_once() {
        let mut e = RuleEngine::new(vec![
            rule(Some("a.exe"), None, None),
            rule(None, Some("c:\\x\\*"), None),
            rule(None, Some("c:\\y\\*"), None),
        ]);
        let procs: Vec<ProcessInfo> = (10..110).map(|pid| proc(pid, "b.exe", 0.0, 0)).collect();
        let mut calls = 0;
        let mut path_of = |_: &ProcessInfo, _: Detail| {
            calls += 1;
            Some("C:\\z\\b.exe".to_owned())
        };
        assert!(e.tick(Instant::now(), &procs, &mut path_of).is_empty());
        assert_eq!(calls, 100, "two path rules, one lookup per process");
        assert!(e.state.is_empty(), "nothing matched, nothing to remember");
    }

    #[test]
    fn unresolvable_path_never_matches() {
        let mut e = RuleEngine::new(vec![rule(None, Some("*"), None)]);
        let procs = [proc(10, "x.exe", 0.0, 0)];
        assert!(e.tick(Instant::now(), &procs, &mut no_path).is_empty());
    }

    #[test]
    fn set_rules_resets_state_only_when_rules_change() {
        let mut e = RuleEngine::new(vec![rule(Some("a.exe"), None, None)]);
        let now = Instant::now();
        let procs = [proc(10, "a.exe", 0.0, 0)];
        assert_eq!(e.tick(now, &procs, &mut no_path).len(), 2);

        // Same rules: the instance stays marked as fired.
        e.set_rules(vec![rule(Some("a.exe"), None, None)]);
        assert!(e.tick(now, &procs, &mut no_path).is_empty());

        // Different rules: state is cleared and the new rule fires.
        let mut kill = rule(Some("a.exe"), None, None);
        kill.actions = vec![Action::Kill];
        e.set_rules(vec![kill]);
        let d = e.tick(now, &procs, &mut no_path);
        assert!(matches!(
            d.as_slice(),
            [Decision::Apply {
                action: Action::Kill,
                ..
            }]
        ));
    }

    #[test]
    fn gpu_condition() {
        let cond = Condition {
            gpu_above: Some(50.0),
            for_secs: 2,
            ..Default::default()
        };
        let r = rule(Some("game.exe"), None, Some(cond));
        assert!(r.validate().is_ok());
        let mut e = RuleEngine::new(vec![r]);
        let t0 = Instant::now();
        let at = |s| t0 + Duration::from_secs(s);
        let game = |gpu| ProcessInfo {
            gpu_percent: gpu,
            ..proc(10, "game.exe", 1.0, 0)
        };
        assert!(e.tick(at(0), &[game(80.0)], &mut no_path).is_empty());
        assert!(e.tick(at(1), &[game(10.0)], &mut no_path).is_empty());
        assert!(e.tick(at(2), &[game(80.0)], &mut no_path).is_empty());
        assert_eq!(e.tick(at(4), &[game(80.0)], &mut no_path).len(), 2);
    }

    #[test]
    fn ending_every_program_is_refused_however_spelled() {
        let rule = |m: &str| {
            crate::Config::from_toml(&format!(
                "[[rule]]\nname = \"r\"\nmatch = {{ {m} }}\nactions = [\"kill\"]\n"
            ))
        };
        let kill = |e: &str| crate::Config::from_toml(&format!("[[kill]]\n{e}\n"));
        for m in [r#"name = "*.exe""#, r#"name = "**""#, r#"path = "*""#] {
            assert!(rule(m).is_err(), "{m}");
        }
        assert!(kill(r#"name = "*.exe""#).is_err());
        for m in [
            r#"name = "xmrig*.exe""#,
            r#"name = "*.exe", cmdline = "vitest""#,
            r#"path = "*", name = "miner.exe""#,
        ] {
            assert!(rule(m).is_ok(), "{m}");
        }
        assert!(kill("name = \"*.exe\"\ncmdline = \"vitest\"").is_ok());
    }

    #[test]
    fn match_all_command_lines_do_not_bypass_end_guards() {
        for action in ["kill", "suspend"] {
            for cmdline in ["", "*", "**", "***"] {
                let config = format!(
                    "[[rule]]\nname = \"r\"\nmatch = {{ name = \"*.exe\", cmdline = \"{cmdline}\" }}\nactions = [\"{action}\"]\n"
                );
                let control = config.replace("*.exe", "miner.exe");
                assert!(crate::Config::from_toml(&control).is_ok());
                assert!(
                    crate::Config::from_toml(&config).is_err(),
                    "EXPECTED: match-all {action} refused; ACTUAL: accepted {cmdline:?}"
                );
            }
        }
        for cmdline in ["*", "**", "***"] {
            let config = format!("[[kill]]\nname = \"*.exe\"\ncmdline = \"{cmdline}\"\n");
            assert!(crate::Config::from_toml(&config.replace("*.exe", "miner.exe")).is_ok());
            assert!(
                crate::Config::from_toml(&config).is_err(),
                "EXPECTED: match-all kill entry refused; ACTUAL: accepted {cmdline:?}"
            );
        }
        for cmdline in ["vitest", "*vitest*", "node *"] {
            let config = format!("[[kill]]\nname = \"*.exe\"\ncmdline = \"{cmdline}\"\n");
            assert!(crate::Config::from_toml(&config).is_ok());
        }
    }

    #[test]
    fn rejects_non_finite_and_out_of_range_condition_thresholds() {
        for valid in [
            "[[rule]]\nname = \"r\"\nmatch = { name = \"app.exe\" }\nwhen = { cpu_above = 50.0, gpu_above = 80.0 }\nactions = [{ cpu_cap_relative = 0.5 }]\n",
            "[[rule]]\nname = \"r\"\nmatch = { name = \"app.exe\" }\nwhen = { cpu_above = 0.0, gpu_above = 100.0 }\nactions = [\"eco_qos\"]\n",
        ] {
            assert!(crate::Config::from_toml(valid).is_ok(), "{valid}");
        }
        for bad in [
            "[[rule]]\nname = \"r\"\nmatch = { name = \"app.exe\" }\nwhen = { cpu_above = nan }\nactions = [{ cpu_cap_relative = 0.5 }]\n",
            "[[rule]]\nname = \"r\"\nmatch = { name = \"app.exe\" }\nwhen = { cpu_above = inf }\nactions = [\"eco_qos\"]\n",
            "[[rule]]\nname = \"r\"\nmatch = { name = \"app.exe\" }\nwhen = { cpu_above = -1.0 }\nactions = [\"eco_qos\"]\n",
            "[[rule]]\nname = \"r\"\nmatch = { name = \"app.exe\" }\nwhen = { gpu_above = nan }\nactions = [\"eco_qos\"]\n",
            "[[rule]]\nname = \"r\"\nmatch = { name = \"app.exe\" }\nwhen = { gpu_above = 101.0 }\nactions = [\"eco_qos\"]\n",
        ] {
            assert!(crate::Config::from_toml(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn relative_caps_need_a_threshold_above_zero() {
        let mut r = rule(Some("a.exe"), None, None);
        r.actions = vec![Action::CpuCapRelative(0.5)];
        r.when = Some(Condition {
            cpu_above: Some(0.0),
            ..Default::default()
        });
        assert_eq!(
            r.validate().unwrap_err(),
            "cpu_cap_relative needs `when.cpu_above` above 0"
        );
        r.when = Some(Condition {
            cpu_above: Some(0.5),
            ..Default::default()
        });
        assert!(r.validate().is_ok());
        // A 0% threshold stays valid for other actions.
        r.actions = vec![Action::EcoQos];
        r.when = Some(Condition {
            cpu_above: Some(0.0),
            ..Default::default()
        });
        assert!(r.validate().is_ok());
    }
}
