//! Original visual policy workspace; preview executes only the pure policy engine.
use crate::i18n::LocalDecimal;
use crate::i18n::PercentAffix;
use eframe::egui::{self, Ui};
use wtm_policy::{
    Action, Condition, Config, Day, Hours, IoLevel, Matcher, MemoryLevel, Only, PowerIs, Preset,
    PriorityLevel, Rule,
};
#[derive(Default)]
pub struct View {
    draft: Option<Rule>,
    original_name: Option<String>,
    preview: Vec<String>,
    previewed: bool,
    pending: Option<(String, String, String)>,
    /// The draft rule the pending review saves, if it saves one.
    pending_rule: Option<Rule>,
    /// The rule sent to the service; the draft is kept until the
    /// configuration loaded afterwards has it, so a failed save loses nothing.
    saving: Option<Rule>,
    error: Option<String>,
}
fn pattern(ui: &mut Ui, label: &str, value: &mut Option<String>) {
    let mut text = value.clone().unwrap_or_default();
    ui.horizontal_wrapped(|ui| {
        let label = ui.label(crate::i18n::tr(label));
        if ui
            .add(
                egui::TextEdit::singleline(&mut text)
                    .desired_width(320.0)
                    .char_limit(512),
            )
            .labelled_by(label.id)
            .changed()
        {
            *value = (!text.trim().is_empty()).then_some(text);
        }
    });
}
fn threshold(ui: &mut Ui, label: &str, value: &mut Option<f32>) {
    let mut enabled = value.is_some();
    ui.horizontal_wrapped(|ui| {
        let label = ui.checkbox(&mut enabled, crate::i18n::tr(label));
        if label.changed() {
            *value = enabled.then_some(20.0);
        }
        if let Some(value) = value {
            ui.add(
                egui::Slider::new(value, 0.1..=100.0)
                    .local_decimal()
                    .clamping(egui::SliderClamping::Edits)
                    .percent_affix(),
            )
            .labelled_by(label.id);
        }
    });
}
/// A time of day in minutes, shown and typed as `09:30`.
fn clock(ui: &mut Ui, label: egui::Id, value: &mut u16) {
    ui.add(
        egui::DragValue::new(value)
            .range(0..=24 * 60 - 1)
            .speed(5.0)
            .custom_formatter(|v, _| wtm_policy::format_clock(v as u16))
            .custom_parser(|text| wtm_policy::parse_clock(text).map(f64::from)),
    )
    .labelled_by(label);
}
/// When the rule applies at all: power source, hours and days.
fn only_when(ui: &mut Ui, only: &mut Option<Only>) {
    let mut edited = only.clone().unwrap_or_default();
    ui.horizontal_wrapped(|ui| {
        let label = ui.label(crate::i18n::tr("Power source"));
        let name = |p: Option<PowerIs>| {
            crate::i18n::tr(p.map_or("Any power source", |p: PowerIs| p.label()))
        };
        egui::ComboBox::from_id_salt("rule-power")
            .selected_text(name(edited.power))
            .show_ui(ui, |ui| {
                for p in [None, Some(PowerIs::Battery), Some(PowerIs::PluggedIn)] {
                    ui.selectable_value(&mut edited.power, p, name(p));
                }
            })
            .response
            .labelled_by(label.id);
    });
    ui.horizontal_wrapped(|ui| {
        let mut enabled = edited.hours.is_some();
        let label = ui.checkbox(&mut enabled, crate::i18n::tr("Only between these hours"));
        if label.changed() {
            edited.hours = enabled.then_some(Hours {
                from: 9 * 60,
                to: 18 * 60,
            });
        }
        if let Some(hours) = &mut edited.hours {
            clock(ui, label.id, &mut hours.from);
            ui.label("–");
            clock(ui, label.id, &mut hours.to);
            if hours.overnight() {
                ui.weak(crate::i18n::tr("Ends the next day"));
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(crate::i18n::tr("Days"));
        for day in Day::ALL {
            // No day chosen means every day.
            let on = edited.days.is_empty() || edited.days.contains(&day);
            if ui
                .selectable_label(on, crate::i18n::tr(day.label()))
                .clicked()
            {
                let mut days: Vec<Day> = Day::ALL
                    .into_iter()
                    .filter(|d| (edited.days.is_empty() || edited.days.contains(d)) != (*d == day))
                    .collect();
                if days.len() == Day::ALL.len() {
                    days.clear();
                } else if days.is_empty() {
                    // The last day stays: a rule for no day never applies.
                    days.push(day);
                }
                edited.days = days;
            }
        }
    });
    if !edited.is_empty() {
        ui.weak(crate::i18n::tr(
            "Outside this, the rule takes back what it changed. Programs it ended stay closed.",
        ));
    }
    *only = (!edited.is_empty()).then_some(edited);
}
/// "On battery · 09:00-18:00 · Mon, Tue" for the list of saved rules.
fn describe_only(only: &Only) -> String {
    let mut parts = Vec::new();
    if let Some(power) = only.power {
        parts.push(crate::i18n::tr(power.label()).to_owned());
    }
    if let Some(hours) = only.hours {
        parts.push(hours.to_string());
    }
    if !only.days.is_empty() {
        let days: Vec<_> = only
            .days
            .iter()
            .map(|d| crate::i18n::tr(d.label()))
            .collect();
        parts.push(days.join(", "));
    }
    parts.join(" · ")
}
/// "Tell me when it uses more than 4 GB for ten minutes", over all of an
/// app's processes.
fn new_alert() -> Rule {
    Rule {
        name: String::new(),
        matcher: Matcher::default(),
        when: Some(Condition {
            memory_above_mb: Some(4096),
            for_secs: 600,
            total: true,
            ..Default::default()
        }),
        only: None,
        actions: vec![Action::Notify],
    }
}
impl View {
    pub fn show(
        &mut self,
        ui: &mut Ui,
        data: &crate::backend::Data,
    ) -> Option<crate::backend::UiCommand> {
        let Some(Ok((_, text))) = &data.config else {
            ui.weak(crate::i18n::tr(
                "Load the service configuration to edit policies.",
            ));
            return None;
        };
        let config = match Config::from_toml(text) {
            Ok(c) => c,
            Err(e) => {
                ui.label(e.to_string());
                return None;
            }
        };
        if let Some(rule) = self.saving.take_if(|r| config.rules.contains(r)) {
            // Changed again meanwhile: those edits stay open.
            if self.draft.as_ref() == Some(&rule) {
                self.draft = None;
                self.original_name = None;
                self.preview.clear();
                self.previewed = false;
            }
        }
        let admin = matches!(data.mode, crate::backend::Mode::Service { admin: true, .. });
        let mut proposed = None;
        let mut proposed_rule = None;
        crate::theme::card(ui, crate::i18n::tr("Protection profiles"), |ui| {
            ui.weak(crate::i18n::tr("Profiles change RustWTM policy settings after review; they do not silently change Windows power plans."));
            ui.horizontal_wrapped(|ui| {
                for (label, preset) in [
                    ("Work", Preset::Balanced),
                    ("Game", Preset::Gentle),
                    ("Battery", Preset::Strict),
                ] {
                    if ui.button(crate::i18n::tr(label)).clicked() {
                        proposed = Some(wtm_policy::set_preset(text, preset).map(|next| {
                            (
                                next,
                                format!(
                                    "{}: {}",
                                    crate::i18n::tr(label),
                                    crate::i18n::tr(preset.description())
                                ),
                            )
                        }));
                    }
                }
            });
        });
        crate::theme::card(ui, crate::i18n::tr("Saved rules"), |ui| {
            if config.rules.is_empty() {
                ui.weak(crate::i18n::tr("No saved process rules."));
            }
            for rule in &config.rules {
                ui.horizontal_wrapped(|ui| {
                    let title = ui.strong(&rule.name).interact(egui::Sense::click());
                    let mut edit = false;
                    let mut remove = false;
                    crate::context_actions::menu(&title, ("saved-rule", &rule.name), |ui| {
                        crate::context_actions::copy(ui, crate::i18n::tr("Rule name"), || {
                            rule.name.clone()
                        });
                        edit = crate::context_actions::action(ui, crate::i18n::tr("Edit rule"));
                        remove = crate::context_actions::action(ui, crate::i18n::tr("Remove rule"));
                    });
                    ui.weak(
                        rule.actions
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(" · "),
                    );
                    if let Some(only) = &rule.only {
                        ui.weak(describe_only(only));
                    }
                    if ui.button(crate::i18n::tr("Edit rule")).clicked() || edit {
                        self.draft = Some(rule.clone());
                        self.original_name = Some(rule.name.clone());
                        self.preview.clear();
                        self.previewed = false;
                    }
                    if ui.button(crate::i18n::tr("Remove rule")).clicked() || remove {
                        proposed = Some(wtm_policy::rule_editor::remove(text, &rule.name).map(
                            |next| {
                                (
                                    next,
                                    format!("{}: {}", crate::i18n::tr("Remove rule"), rule.name),
                                )
                            },
                        ));
                    }
                });
            }
            if ui.button(crate::i18n::tr("New rule")).clicked() {
                self.original_name = None;
                self.draft = Some(Rule {
                    name: String::new(),
                    matcher: Matcher::default(),
                    when: None,
                    only: None,
                    actions: vec![Action::EcoQos],
                });
                self.preview.clear();
                self.previewed = false;
            }
            if ui.button(crate::i18n::tr("New alert")).clicked() {
                self.original_name = None;
                self.draft = Some(new_alert());
                self.preview.clear();
                self.previewed = false;
            }
        });
        if let Some(rule) = &mut self.draft {
            let mut preview = false;
            let mut save = false;
            let mut remove = None;
            let mut add = None;
            crate::theme::card(ui, crate::i18n::tr("Rule editor"), |ui| {
                ui.horizontal_wrapped(|ui| {
                    let label = ui.label(crate::i18n::tr("Rule name"));
                    ui.add(
                        egui::TextEdit::singleline(&mut rule.name)
                            .desired_width(320.0)
                            .char_limit(128),
                    )
                    .labelled_by(label.id);
                });
                pattern(ui, "Executable pattern", &mut rule.matcher.name);
                pattern(ui, "Full path pattern", &mut rule.matcher.path);
                pattern(ui, "Command line pattern", &mut rule.matcher.cmdline);
                let alert = rule.is_alert();
                let mut conditional = rule.when.is_some();
                if ui
                    .checkbox(
                        &mut conditional,
                        crate::i18n::tr("Wait for sustained resource usage"),
                    )
                    .changed()
                {
                    rule.when = conditional.then_some(Condition {
                        cpu_above: Some(20.0),
                        for_secs: 10,
                        ..Default::default()
                    });
                }
                if let Some(when) = &mut rule.when {
                    threshold(ui, "CPU above", &mut when.cpu_above);
                    threshold(ui, "GPU above", &mut when.gpu_above);
                    let mut enabled = when.memory_above_mb.is_some();
                    ui.horizontal_wrapped(|ui| {
                        let label = ui.checkbox(&mut enabled, crate::i18n::tr("Memory above"));
                        if label.changed() {
                            when.memory_above_mb = enabled.then_some(1024);
                        }
                        if let Some(v) = &mut when.memory_above_mb {
                            ui.add(
                                egui::DragValue::new(v)
                                    .range(1..=1_048_576)
                                    .clamp_existing_to_range(false)
                                    .suffix(" MiB"),
                            )
                            .labelled_by(label.id);
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        let label = ui.label(crate::i18n::tr("Sustained for"));
                        ui.add(
                            egui::DragValue::new(&mut when.for_secs)
                                .range(1..=86400)
                                .clamp_existing_to_range(false)
                                .suffix(crate::i18n::tr(" s")),
                        )
                        .labelled_by(label.id);
                    });
                    // Shown when set, so it can be taken off again after
                    // another action was added.
                    if alert || when.total {
                        ui.checkbox(
                            &mut when.total,
                            crate::i18n::tr("Add up all matching programs"),
                        );
                    }
                }
                only_when(ui, &mut rule.only);
                ui.separator();
                ui.strong(crate::i18n::tr("Actions"));
                for (index, action) in rule.actions.iter_mut().enumerate() {
                    ui.horizontal_wrapped(|ui| {
                        let label = ui.label(crate::i18n::message(&action.to_string()));
                        match action {
                            Action::CpuCap(v) => {
                                ui.add(
                                    egui::Slider::new(v, 0.1..=100.0)
                                        .local_decimal()
                                        .clamping(egui::SliderClamping::Edits)
                                        .percent_affix(),
                                )
                                .labelled_by(label.id);
                            }
                            Action::CpuCapRelative(v) => {
                                ui.add(
                                    egui::Slider::new(v, 0.01..=1.0)
                                        .local_decimal()
                                        .clamping(egui::SliderClamping::Edits),
                                )
                                .labelled_by(label.id);
                            }
                            Action::MemoryCapMb(v) => {
                                ui.add(
                                    egui::DragValue::new(v)
                                        .range(1..=1_048_576)
                                        .clamp_existing_to_range(false)
                                        .suffix(" MiB"),
                                )
                                .labelled_by(label.id);
                            }
                            Action::Priority(v) => {
                                egui::ComboBox::from_id_salt(("rule-priority", index))
                                    .selected_text(format!("{v:?}"))
                                    .show_ui(ui, |ui| {
                                        for p in [
                                            PriorityLevel::Idle,
                                            PriorityLevel::BelowNormal,
                                            PriorityLevel::Normal,
                                            PriorityLevel::AboveNormal,
                                        ] {
                                            ui.selectable_value(v, p, format!("{p:?}"));
                                        }
                                    })
                                    .response
                                    .labelled_by(label.id);
                            }
                            Action::IoPriority(v) => {
                                egui::ComboBox::from_id_salt(("rule-io", index))
                                    .selected_text(crate::i18n::tr(&v.to_string()))
                                    .show_ui(ui, |ui| {
                                        for l in [IoLevel::VeryLow, IoLevel::Low] {
                                            ui.selectable_value(
                                                v,
                                                l,
                                                crate::i18n::tr(&l.to_string()),
                                            );
                                        }
                                    })
                                    .response
                                    .labelled_by(label.id);
                            }
                            Action::MemoryPriority(v) => {
                                egui::ComboBox::from_id_salt(("rule-memory", index))
                                    .selected_text(crate::i18n::tr(&v.to_string()))
                                    .show_ui(ui, |ui| {
                                        for l in [
                                            MemoryLevel::VeryLow,
                                            MemoryLevel::Low,
                                            MemoryLevel::Medium,
                                            MemoryLevel::BelowNormal,
                                        ] {
                                            ui.selectable_value(
                                                v,
                                                l,
                                                crate::i18n::tr(&l.to_string()),
                                            );
                                        }
                                    })
                                    .response
                                    .labelled_by(label.id);
                            }
                            _ => {}
                        }
                        if ui.small_button(crate::i18n::tr("Remove action")).clicked() {
                            remove = Some(index);
                        }
                    });
                }
                ui.menu_button(crate::i18n::tr("Add action"), |ui| {
                    for action in [
                        Action::Notify,
                        Action::EcoQos,
                        Action::Priority(PriorityLevel::BelowNormal),
                        Action::IoPriority(IoLevel::Low),
                        Action::MemoryPriority(MemoryLevel::Low),
                        Action::CpuCap(25.0),
                        Action::CpuCapRelative(0.5),
                        Action::MemoryCapMb(1024),
                        Action::TrimMemory,
                        Action::Suspend,
                        Action::Kill,
                    ] {
                        if ui
                            .button(crate::i18n::message(&action.to_string()))
                            .clicked()
                        {
                            add = Some(action);
                            ui.close();
                        }
                    }
                });
                if rule.actions.contains(&Action::Notify) {
                    ui.weak(crate::i18n::tr(
                        "Notify changes nothing in the program, so it also works in Monitoring only.",
                    ));
                }
                if wtm_policy::rule_editor::destructive(rule) {
                    crate::theme::colored(
                        ui,
                        crate::theme::warn(),
                        crate::i18n::tr(
                            "This rule can suspend or terminate matching programs. Review its scope carefully.",
                        ),
                    );
                }
                ui.horizontal_wrapped(|ui| {
                    preview = ui
                        .button(crate::i18n::tr("Preview on current sample"))
                        .clicked();
                    save = ui.button(crate::i18n::tr("Review rule changes")).clicked();
                });
            });
            if let Some(index) = remove {
                rule.actions.remove(index);
            }
            if let Some(action) = add
                && rule.actions.len() < 8
            {
                rule.actions.push(action);
            }
            if preview {
                self.preview.clear();
                self.previewed = false;
                match wtm_policy::rule_editor::replace(text, self.original_name.as_deref(), rule) {
                    Err(e) => self.error = Some(e),
                    Ok(_) => {
                        self.error = None;
                        if let Some(snapshot) = &data.snapshot {
                            self.previewed = true;
                            // Shows what the rule does while it applies.
                            let always = Rule {
                                only: None,
                                ..rule.clone()
                            };
                            let mut engine = wtm_policy::RuleEngine::new(vec![always]);
                            let now = std::time::Instant::now();
                            let mut lookup =
                                |p: &wtm_core::ProcessInfo, detail: wtm_policy::Detail| {
                                    let key = (p.pid, p.create_time);
                                    match detail {
                                        wtm_policy::Detail::Path => {
                                            data.image_paths.get(&key).cloned()
                                        }
                                        wtm_policy::Detail::CommandLine => {
                                            data.command_lines.get(&key).cloned()
                                        }
                                    }
                                };
                            let mut decisions = engine.tick(now, &snapshot.processes, &mut lookup);
                            decisions.extend(
                                engine.tick(
                                    now + std::time::Duration::from_secs(
                                        rule.when
                                            .as_ref()
                                            .map_or(0, |w| w.for_secs)
                                            .saturating_add(1),
                                    ),
                                    &snapshot.processes,
                                    &mut lookup,
                                ),
                            );
                            self.preview = decisions
                                .iter()
                                .take(64)
                                .filter_map(|d| match d {
                                    wtm_policy::Decision::Apply { target, action, .. } => {
                                        Some(format!(
                                            "{} · PID {} → {}",
                                            target.name, target.pid, action
                                        ))
                                    }
                                    wtm_policy::Decision::Notify { message, .. } => {
                                        Some(crate::i18n::message(message).into_owned())
                                    }
                                    _ => None,
                                })
                                .collect();
                        }
                    }
                }
            }
            if save {
                proposed_rule = Some(rule.clone());
                proposed = Some(
                    wtm_policy::rule_editor::replace(text, self.original_name.as_deref(), rule)
                        .map(|next| (next, crate::i18n::tr("Save process rule").into())),
                );
            }
            ui.weak(crate::i18n::tr("Preview executes no actions. It assumes this sample persists for the configured duration and uses only cached paths and command lines."));
            if rule.only.is_some() {
                ui.weak(crate::i18n::tr(
                    "The preview leaves out the power source, hours and days.",
                ));
            }
            if self.previewed && self.preview.is_empty() {
                ui.weak(crate::i18n::tr(
                    "No matching programs in the cached sample.",
                ));
            }
            for row in &self.preview {
                ui.label(row);
            }
        }
        if let Some(result) = proposed {
            match result {
                Ok((next, description)) => {
                    self.pending = Some((text.clone(), next, description));
                    self.pending_rule = proposed_rule;
                    self.error = None
                }
                Err(e) => self.error = Some(e),
            }
        }
        if let Some(e) = &self.error {
            crate::theme::colored(ui, crate::theme::warn(), e);
        }
        let mut command = None;
        if let Some((base, next, description)) = self.pending.clone() {
            let mut save = false;
            let mut cancel = false;
            let modal=egui::Modal::new(egui::Id::unique("policy-review"))
        .frame(crate::theme::dialog_frame(ui.ctx()))
        .show(ui.ctx(),|ui|{
    ui.set_max_width(680.0);ui.heading(crate::i18n::tr("Review policy changes"));ui.label(&description);
    ui.weak(crate::i18n::tr("Safety checks and Monitoring only still apply. Matching rules may act on running programs immediately after saving."));
    egui::ScrollArea::vertical().max_height(280.0).show(ui,|ui|{ui.monospace(&next);});
    ui.horizontal(|ui|{save=crate::theme::primary_action(ui,admin&&text==&base,crate::i18n::tr("Save reviewed configuration")).clicked();cancel=ui.button(crate::i18n::tr("Cancel")).clicked();});
    if text!=&base{ui.label(crate::i18n::tr("Configuration changed. Close this review and prepare it again."));}
   });
            if save {
                command = Some(crate::backend::UiCommand::save_config(&base, next));
                self.pending = None;
                match self.pending_rule.take() {
                    // Kept until the reloaded configuration has it.
                    Some(rule) => self.saving = Some(rule),
                    None => {
                        self.draft = None;
                        self.original_name = None;
                        self.preview.clear();
                        self.previewed = false;
                    }
                }
            } else if cancel || modal.should_close() {
                self.pending = None;
                self.pending_rule = None;
            }
        }
        command
    }
}

#[cfg(test)]
impl View {
    pub fn fixture() -> Self {
        Self {
            draft: Some(Rule {
                name: "Background compiler budget".into(),
                matcher: Matcher {
                    name: Some("compiler.exe".into()),
                    path: None,
                    cmdline: None,
                },
                when: Some(Condition {
                    cpu_above: Some(25.0),
                    for_secs: 10,
                    ..Default::default()
                }),
                only: None,
                actions: vec![Action::EcoQos, Action::CpuCap(25.0)],
            }),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::kittest::Queryable;
    #[test]
    fn empty_rule_preview_reports_no_matches_without_saving() {
        let data = crate::backend::Data {
            config: Some(Ok(("fixture".into(), "dry_run=true".into()))),
            snapshot: Some(std::sync::Arc::new(wtm_core::Snapshot {
                processes: vec![],
                system: Default::default(),
                interval: None,
                taken_at_ms: 0,
                net_traced: false,
            })),
            ..Default::default()
        };
        let mut h = egui_kittest::Harness::builder()
            .allow_missing_glyphs()
            .with_size([1100.0, 1800.0])
            .build_ui_state(
                move |ui, v: &mut View| {
                    assert!(v.show(ui, &data).is_none());
                },
                View::fixture(),
            );
        h.run();
        h.get_by_label("Preview on current sample").click();
        h.run();
        assert!(
            h.query_by_label("No matching programs in the cached sample.")
                .is_some()
        );
        assert!(h.state().pending.is_none());
    }

    #[test]
    fn a_new_alert_only_notifies_and_adds_up_the_app() {
        let data = crate::backend::Data {
            config: Some(Ok(("fixture".into(), "dry_run = true\n".into()))),
            ..Default::default()
        };
        let mut h = egui_kittest::Harness::builder()
            .allow_missing_glyphs()
            .with_size([1100.0, 1800.0])
            .build_ui_state(
                move |ui, v: &mut View| {
                    v.show(ui, &data);
                },
                View::default(),
            );
        h.run();
        h.get_by_label("New alert").click();
        h.run();
        let draft = h.state().draft.clone().unwrap();
        assert!(draft.is_alert() && draft.when.unwrap().total);
        // Processes can also be measured one by one.
        h.get_by_label("Add up all matching programs").click();
        h.run();
        let draft = h.state().draft.clone().unwrap();
        assert!(!draft.when.unwrap().total);
        // An ordinary rule does not offer the sum.
        h.get_by_label("New rule").click();
        h.run();
        assert!(h.query_by_label("Add up all matching programs").is_none());
    }

    #[test]
    fn hours_and_days_are_chosen_in_the_editor() {
        let data = crate::backend::Data {
            config: Some(Ok(("fixture".into(), "dry_run = true\n".into()))),
            ..Default::default()
        };
        let mut h = egui_kittest::Harness::builder()
            .allow_missing_glyphs()
            .with_size([1100.0, 1800.0])
            .build_ui_state(
                move |ui, v: &mut View| {
                    v.show(ui, &data);
                },
                View::fixture(),
            );
        h.run();
        let only = |h: &egui_kittest::Harness<'_, View>| h.state().draft.clone().unwrap().only;
        assert_eq!(only(&h), None, "a rule applies always unless limited");
        h.get_by_label("Only between these hours").click();
        h.run();
        h.get_by_label("Sun").click();
        h.run();
        let limited = only(&h).unwrap();
        assert_eq!(limited.hours.unwrap().to_string(), "09:00-18:00");
        assert_eq!(limited.days, Day::ALL[..6]);
        assert_eq!(
            describe_only(&limited),
            "09:00-18:00 · Mon, Tue, Wed, Thu, Fri, Sat"
        );
        // Every day again, and no hours: nothing is left to limit.
        h.get_by_label("Sun").click();
        h.run();
        // The two times share the checkbox's label.
        h.get_by_role_and_label(egui::accesskit::Role::CheckBox, "Only between these hours")
            .click();
        h.run();
        assert_eq!(only(&h), None);
        // The last day cannot be taken off.
        for day in Day::ALL {
            h.get_by_label(day.label()).click();
            h.run();
        }
        assert_eq!(only(&h).unwrap().days, [Day::Sun]);
    }

    #[test]
    fn a_rule_draft_is_kept_until_the_saved_rule_is_loaded() {
        use std::sync::{Arc, Mutex};
        let data = Arc::new(Mutex::new(crate::backend::Data {
            config: Some(Ok(("fixture".into(), "dry_run = true\n".into()))),
            mode: crate::backend::Mode::Service {
                admin: true,
                verified: true,
            },
            ..Default::default()
        }));
        let sent = Arc::new(Mutex::new(None));
        let (shared, out) = (data.clone(), sent.clone());
        let mut h = egui_kittest::Harness::builder()
            .allow_missing_glyphs()
            .with_size([1100.0, 1800.0])
            .build_ui_state(
                move |ui, v: &mut View| {
                    if let Some(crate::backend::UiCommand::SaveConfig { toml: text, .. }) =
                        v.show(ui, &shared.lock().unwrap())
                    {
                        *out.lock().unwrap() = Some(text);
                    }
                },
                View::fixture(),
            );
        h.run();
        h.get_by_label("Review rule changes").click();
        h.run();
        h.get_by_label("Save reviewed configuration").click();
        h.run();
        let saved = sent.lock().unwrap().clone().expect("saved");
        // The service has not answered yet, or refused: the draft is kept.
        assert!(
            h.state().draft.is_some(),
            "a failed save would lose the rule"
        );
        // The reloaded file has the rule: the editor closes.
        data.lock().unwrap().config = Some(Ok(("fixture".into(), saved)));
        h.run();
        assert!(h.state().draft.is_none());
    }
}
