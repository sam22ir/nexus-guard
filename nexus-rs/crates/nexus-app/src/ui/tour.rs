//! `--tour <dir>` (demo builds only): walk through every screen in light and dark, save a
//! picture of each as a PNG, then quit. It drives the same `update` the clicks do, so the
//! pictures show real state, but it does not click the widgets.

use std::path::PathBuf;
use std::time::Duration;

use iced::Task;
use iced::window::{self, Screenshot};

use crate::agents::AgentId;
use crate::model::{AuditFilter, Msg, Screen, ServiceAction};
use crate::prefs::ThemePref;
use crate::ui::app::{App, Message};
use nexus_core::policy::Verdict;

#[derive(Debug, Clone)]
pub enum TourMsg {
    Next,
    Shoot(String),
    Saved(String, Screenshot),
}

#[derive(Clone)]
enum Action {
    Msg(Msg),
    /// Select the newest blocked line in the activity log.
    SelectBlocked,
    /// Put the demo agents' settings back as they were (the old `nexus` entry in Claude
    /// Code), so the light and dark runs start from the same place.
    ResetDemoAgents,
}

struct Step {
    name: Option<String>,
    actions: Vec<Action>,
    settle_ms: u64,
}

pub struct Tour {
    dir: PathBuf,
    step: usize,
    steps: Vec<Step>,
}

fn m(msg: Msg) -> Action {
    Action::Msg(msg)
}

fn step(name: &str, theme: &str, settle_ms: u64, actions: Vec<Action>) -> Step {
    Step {
        name: Some(format!("{name}-{theme}")),
        actions,
        settle_ms,
    }
}

fn silent(actions: Vec<Action>) -> Step {
    Step {
        name: None,
        actions,
        settle_ms: 200,
    }
}

impl Tour {
    pub fn new(dir: PathBuf) -> Tour {
        let mut steps = Vec::new();
        for (pref, t) in [(ThemePref::Light, "light"), (ThemePref::Dark, "dark")] {
            let add = |service: &str, label: &str| {
                vec![
                    m(Msg::OpenAdd {
                        service_id: service.to_string(),
                        existing: None,
                    }),
                    m(Msg::AddLabel(label.to_string())),
                ]
            };
            steps.push(silent(vec![m(Msg::SetTheme(pref))]));
            steps.push(step(
                "first-run",
                t,
                500,
                vec![m(Msg::Navigate(Screen::FirstRun))],
            ));
            steps.push(step(
                "services",
                t,
                400,
                vec![
                    m(Msg::Navigate(Screen::Services)),
                    m(Msg::SelectService("supabase".to_string())),
                ],
            ));
            steps.push(step(
                "services-writes-on",
                t,
                300,
                vec![m(Msg::SelectService("vercel".to_string()))],
            ));
            steps.push(step(
                "add-service-form",
                t,
                300,
                vec![
                    m(Msg::OpenAddService),
                    m(Msg::ServiceNameInput("Acme Tools".to_string())),
                    m(Msg::ServiceUrlInput("https://mcp.acme.io/mcp".to_string())),
                ],
            ));
            steps.push(step(
                "service-added",
                t,
                900,
                vec![m(Msg::AddServiceSubmit)],
            ));
            // No accounts, so removing it needs no question and the next theme starts clean.
            steps.push(silent(vec![
                m(Msg::AskRemoveService("acme-tools".to_string())),
                m(Msg::SelectService("supabase".to_string())),
            ]));
            steps.push(step("add-account-form", t, 300, add("supabase", "Staging")));
            steps.push(step(
                "add-account-waiting",
                t,
                1200,
                vec![m(Msg::AddSubmit)],
            ));
            steps.push(silent(vec![m(Msg::CancelSignIn)]));
            let mut device = add("github", "Work laptop");
            device.push(m(Msg::AddSubmit));
            steps.push(step("add-account-device-code", t, 1200, device));
            steps.push(silent(vec![m(Msg::CancelSignIn)]));
            steps.push(step(
                "remove-confirm",
                t,
                300,
                vec![m(Msg::AskRemove {
                    service: "supabase".to_string(),
                    label: "Personal".to_string(),
                })],
            ));
            steps.push(silent(vec![m(Msg::CloseDialog)]));
            steps.push(step(
                "activity",
                t,
                600,
                vec![m(Msg::Navigate(Screen::Activity)), Action::SelectBlocked],
            ));
            steps.push(step(
                "activity-filtered",
                t,
                300,
                vec![
                    m(Msg::SetAuditFilter(AuditFilter::Blocked)),
                    m(Msg::AuditSearch("vercel".to_string())),
                ],
            ));
            steps.push(silent(vec![
                m(Msg::SetAuditFilter(AuditFilter::All)),
                m(Msg::AuditSearch(String::new())),
            ]));
            steps.push(silent(vec![
                Action::ResetDemoAgents,
                m(Msg::ServiceDo(ServiceAction::Remove)),
            ]));
            steps.push(step(
                "agents",
                t,
                700,
                vec![m(Msg::Navigate(Screen::Agents))],
            ));
            steps.push(step(
                "agents-overrides-open",
                t,
                300,
                vec![m(Msg::ToggleOverrides(AgentId::ClaudeCode))],
            ));
            steps.push(silent(vec![m(Msg::ToggleOverrides(AgentId::ClaudeCode))]));
            steps.push(step(
                "agents-replace-confirm",
                t,
                300,
                vec![m(Msg::ConnectAgent(AgentId::ClaudeCode))],
            ));
            steps.push(step(
                "agents-connected",
                t,
                900,
                vec![m(Msg::ConfirmReplace)],
            ));
            steps.push(silent(vec![m(Msg::DismissNotice)]));
            steps.push(step(
                "agents-login-service",
                t,
                900,
                vec![
                    m(Msg::ServiceDo(ServiceAction::SetUp)),
                    m(Msg::ShowConnect(Some(AgentId::Codex))),
                ],
            ));
            steps.push(silent(vec![
                m(Msg::ShowConnect(None)),
                Action::ResetDemoAgents,
                m(Msg::ServiceDo(ServiceAction::Remove)),
            ]));
            steps.push(step(
                "settings",
                t,
                300,
                vec![m(Msg::Navigate(Screen::Settings))],
            ));
            steps.push(step("settings-updates", t, 600, vec![m(Msg::CheckUpdates)]));
            steps.push(step("settings-reset", t, 300, vec![m(Msg::AskReset)]));
            steps.push(silent(vec![m(Msg::CloseDialog)]));
        }
        Tour {
            dir,
            step: 0,
            steps,
        }
    }
}

fn after(ms: u64, msg: TourMsg) -> Task<Message> {
    Task::perform(
        async move {
            tokio::time::sleep(Duration::from_millis(ms)).await;
            msg
        },
        Message::Tour,
    )
}

pub fn start() -> Task<Message> {
    after(2000, TourMsg::Next)
}

pub fn update(app: &mut App, msg: TourMsg) -> Task<Message> {
    match msg {
        TourMsg::Next => {
            let Some(tour) = app.tour.as_mut() else {
                return Task::none();
            };
            let Some(step) = tour.steps.get(tour.step) else {
                return iced::exit();
            };
            let (name, actions, settle) = (step.name.clone(), step.actions.clone(), step.settle_ms);
            tour.step += 1;
            let mut tasks = Vec::new();
            for action in actions {
                let msg = match action {
                    Action::Msg(msg) => msg,
                    Action::SelectBlocked => {
                        let found = app
                            .model
                            .audit
                            .iter()
                            .rposition(|e| e.decision == Verdict::Block);
                        Msg::SelectAudit(found)
                    }
                    Action::ResetDemoAgents => {
                        let home = std::path::Path::new(&app.model.config_dir).join("demo-home");
                        if let Err(e) = crate::fake::seed_demo_home(&home) {
                            eprintln!("tour: could not reset the demo agents: {e}");
                        }
                        Msg::Refresh
                    }
                };
                tasks.push(app.apply(msg));
            }
            tasks.push(match name {
                Some(name) => after(settle, TourMsg::Shoot(name)),
                None => after(settle, TourMsg::Next),
            });
            Task::batch(tasks)
        }
        TourMsg::Shoot(name) => window::oldest()
            .then(|id| id.map_or_else(Task::none, window::screenshot))
            .map(move |shot| Message::Tour(TourMsg::Saved(name.clone(), shot))),
        TourMsg::Saved(name, shot) => {
            if let Some(tour) = &app.tour
                && let Err(e) = save_png(&tour.dir, &name, &shot)
            {
                eprintln!("tour: could not save {name}: {e}");
            }
            after(150, TourMsg::Next)
        }
    }
}

fn save_png(dir: &std::path::Path, name: &str, shot: &Screenshot) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let file = std::fs::File::create(dir.join(format!("{name}.png"))).map_err(|e| e.to_string())?;
    let mut encoder = png::Encoder::new(
        std::io::BufWriter::new(file),
        shot.size.width,
        shot.size.height,
    );
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::High);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer
        .write_image_data(&shot.rgba)
        .map_err(|e| e.to_string())
}
