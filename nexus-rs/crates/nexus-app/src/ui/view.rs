//! The screens. Each function reads the [`Model`] (through `viewmodel`) and returns
//! widgets that send [`Msg`]; nothing here changes state.

use iced::alignment::Vertical;
use iced::widget::text::Wrapping;
use iced::widget::{
    Space, button, center, checkbox, column, container, mouse_area, opaque, pick_list, row,
    scrollable, stack, text, text_input, toggler,
};
use iced::{Element, Font, Length};

use nexus_core::accounts::Account;
use nexus_core::policy::{Mode, Verdict};

use crate::agents::{AgentId, CURSOR_NOTE, ConnState};
use crate::model::{
    AddDialog, AddPhase, AddServiceDialog, AuditFilter, Dialog, Flow, Model, Msg, Notice,
    NoticeKind, Screen, ServiceAction, ServiceInfo, SignInHow, UpdateState,
};
use crate::prefs::ThemePref;
use crate::server::ServerStatus;
use crate::service::ServiceState;
use crate::ui::style::{self, Tone};
use crate::update::UpdateCheck;
use crate::viewmodel::{
    account_count_text, activity_subline, agent_rows, allowed_by_safe_writes, call_text,
    overrides_chip_text, short_time, visible_activity, visible_services,
};

pub type El<'a> = Element<'a, Msg>;

/// A service in the first-run picker.
#[derive(Clone, PartialEq, Eq)]
struct Choice {
    id: String,
    name: String,
}

impl std::fmt::Display for Choice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)
    }
}

/// The id of the account-name box, so the window can focus it when the dialog opens.
pub const ADD_LABEL_ID: &str = "add-label";

/// The ids of the "Add a service" boxes, so the window can focus the first and tests can type.
pub const SERVICE_NAME_ID: &str = "service-name";
pub const SERVICE_URL_ID: &str = "service-url";

/// The id of an account's read-only / safe-writes switch (so tests can find it).
pub fn mode_toggle_id(service: &str, label: &str) -> String {
    format!("mode-{service}-{label}")
}
/// The most Activity rows drawn at once; the search and filters narrow the rest.
const ACTIVITY_ROWS: usize = 300;

/// A scrolling area with a thin neutral scrollbar.
fn scroll<'a>(content: impl Into<El<'a>>) -> iced::widget::Scrollable<'a, Msg> {
    scrollable(content)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new()
                .width(6)
                .scroller_width(6)
                .margin(2)
                .spacing(6),
        ))
        .style(style::scroll)
}

/// A screen title: 20 px, medium.
fn title(s: &str) -> iced::widget::Text<'_> {
    text(s).size(20).font(style::MEDIUM)
}

/// A card's heading: 16 px, medium.
fn heading(s: &str) -> iced::widget::Text<'_> {
    text(s).size(16).font(style::MEDIUM)
}

/// A dialog's heading.
fn dialog_title<'a>(s: impl iced::widget::text::IntoFragment<'a>) -> iced::widget::Text<'a> {
    text(s).size(18).font(style::MEDIUM)
}

/// A row of buttons that share one rounded track, the active one raised (HeroUI's tabs).
fn segmented<'a>(buttons: Vec<El<'a>>) -> El<'a> {
    container(row(buttons).spacing(2))
        .padding(3)
        .style(style::segment_track)
        .into()
}

fn muted<'a>(s: impl iced::widget::text::IntoFragment<'a>) -> iced::widget::Text<'a> {
    text(s).size(13).style(style::muted)
}

fn pill_label(label: &str, tone: Tone) -> El<'_> {
    container(text(label).size(12).font(style::MEDIUM))
        .padding([3, 10])
        .style(style::pill(tone))
        .into()
}

fn dot(tone: Tone) -> El<'static> {
    container(Space::new())
        .width(10)
        .height(10)
        .style(style::dot(tone))
        .into()
}

fn primary_button<'a>(label: &'a str, msg: Option<Msg>) -> iced::widget::Button<'a, Msg> {
    button(text(label).size(14).font(style::MEDIUM))
        .padding([8, 18])
        .on_press_maybe(msg)
        .style(style::primary)
}

fn secondary_button<'a>(label: &'a str, msg: Option<Msg>) -> iced::widget::Button<'a, Msg> {
    button(text(label).size(14).font(style::MEDIUM))
        .padding([8, 18])
        .on_press_maybe(msg)
        .style(style::secondary)
}

fn small_button<'a>(label: &'a str, msg: Msg) -> iced::widget::Button<'a, Msg> {
    button(text(label).size(13).font(style::MEDIUM))
        .padding([6, 14])
        .on_press(msg)
        .style(style::secondary)
}

fn server_tone(status: &ServerStatus) -> (Tone, &'static str) {
    match status {
        ServerStatus::Running { .. } => (Tone::Good, "Server running"),
        ServerStatus::Stopped { .. } => (Tone::Bad, "Server stopped"),
        ServerStatus::NotSetUp => (Tone::Warn, "Server not set up"),
        ServerStatus::Unreadable(_) => (Tone::Bad, "Server settings damaged"),
        ServerStatus::Unknown => (Tone::Neutral, "Checking the server…"),
    }
}

// ---- frame ---------------------------------------------------------------------------

pub fn app(model: &Model, now: u64) -> El<'_> {
    let body: El<'_> = match model.screen {
        Screen::FirstRun => first_run(model),
        Screen::Services => services(model),
        Screen::Activity => activity(model),
        Screen::Agents => agents(model),
        Screen::Settings => settings(model),
    };
    let content = column![body]
        .spacing(14)
        .width(Length::Fill)
        .height(Length::Fill);
    let main = container(content)
        .padding(24)
        .width(Length::Fill)
        .height(Length::Fill);
    let base: El<'_> = if model.screen == Screen::FirstRun {
        main.into()
    } else {
        row![
            sidebar(model),
            container(Space::new())
                .width(1)
                .height(Length::Fill)
                .style(style::separator),
            main
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    };
    let base = container(base)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(style::page);
    let mut layers: Vec<El<'_>> = vec![base.into()];
    if let Some((card, dismiss)) = dialog(model, now) {
        let backdrop = center(opaque(card))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(style::scrim);
        let layer = mouse_area(backdrop);
        let layer = match dismiss {
            Some(msg) => layer.on_press(msg),
            None => layer,
        };
        layers.push(opaque(layer));
    }
    // The notice floats over the bottom of the window, above everything. It takes no
    // room, so the page never moves when one appears or goes away (it used to push the
    // page down, and a click aimed at a button could land on the banner's space).
    if let Some(notice) = &model.notice {
        layers.push(toast(notice));
    }
    if layers.len() == 1 {
        return layers.remove(0);
    }
    stack(layers).into()
}

/// The notice, as a bar along the bottom of the window. Only the bar itself catches the
/// mouse; the rest of this layer lets clicks through to the page below.
fn toast(notice: &Notice) -> El<'_> {
    container(container(banner(notice)).max_width(760).width(Length::Fill))
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(18)
        .align_x(iced::alignment::Horizontal::Center)
        .align_y(Vertical::Bottom)
        .into()
}

fn banner(notice: &Notice) -> El<'_> {
    let tone = match notice.kind {
        NoticeKind::Info => Tone::Accent,
        NoticeKind::Error => Tone::Bad,
    };
    let mut actions = row![].spacing(8).align_y(Vertical::Center);
    if let Some(link) = &notice.link {
        actions = actions.push(
            button(text(&link.label).size(13).font(style::MEDIUM))
                .padding([5, 12])
                .on_press(Msg::OpenNoticeLink)
                .style(style::secondary),
        );
    }
    actions = actions.push(
        button(text("Dismiss").size(13).font(style::MEDIUM))
            .padding([5, 12])
            .on_press(Msg::DismissNotice)
            .style(style::secondary),
    );
    container(
        row![text(&notice.text).size(14).width(Length::Fill), actions]
            .spacing(12)
            .align_y(Vertical::Center),
    )
    .padding([10, 14])
    .width(Length::Fill)
    .style(style::banner(tone))
    .into()
}

fn nav_button(label: &str, screen: Screen, current: Screen) -> El<'_> {
    button(text(label).size(14).font(if screen == current {
        style::MEDIUM
    } else {
        style::REGULAR
    }))
    .width(Length::Fill)
    .padding([9, 12])
    .on_press(Msg::Navigate(screen))
    .style(style::flat(screen == current))
    .into()
}

fn sidebar(model: &Model) -> El<'_> {
    let (tone, label) = server_tone(&model.server);
    let content = column![
        column![
            text("Nexus").size(20).font(style::MEDIUM),
            text("Your accounts, one door").size(12).style(style::muted),
        ]
        .spacing(2),
        column![
            nav_button("Services", Screen::Services, model.screen),
            nav_button("Activity", Screen::Activity, model.screen),
            nav_button("Agents", Screen::Agents, model.screen),
            nav_button("Settings", Screen::Settings, model.screen),
        ]
        .spacing(4),
        Space::new().height(Length::Fill),
        row![dot(tone), text(label).size(13)]
            .spacing(8)
            .align_y(Vertical::Center),
    ]
    .spacing(22);
    container(content)
        .padding(16)
        .width(220)
        .height(Length::Fill)
        .style(style::sidebar)
        .into()
}

// ---- services ------------------------------------------------------------------------

fn how_badge(how: SignInHow) -> El<'static> {
    match how {
        SignInHow::Browser => pill_label("Browser", Tone::Neutral),
        SignInHow::DeviceCode => pill_label("Device code", Tone::Neutral),
        SignInHow::None => pill_label("Display only", Tone::Warn),
    }
}

fn services(model: &Model) -> El<'_> {
    let mut list = column![].spacing(4);
    let rows = visible_services(model);
    if rows.is_empty() {
        list = list.push(muted("No service matches that search.").size(14));
    }
    for service in rows {
        let count = model.accounts_of(&service.id).count();
        let selected = model.selected_service.as_deref() == Some(service.id.as_str());
        let item = row![
            column![text(&service.name).size(14).font(style::MEDIUM), {
                let counts = text(account_count_text(count)).size(12);
                if count > 0 {
                    counts.style(style::toned(Tone::Good))
                } else {
                    counts.style(style::muted)
                }
            },]
            .spacing(2)
            .width(Length::Fill),
            how_badge(service.how),
        ]
        .spacing(8)
        .align_y(Vertical::Center);
        list = list.push(
            button(item)
                .width(Length::Fill)
                .padding([9, 12])
                .on_press(Msg::SelectService(service.id.clone()))
                .style(style::flat(selected)),
        );
    }
    let left = container(
        column![
            text_input("Search services", &model.service_search)
                .id("service-search")
                .on_input(Msg::ServiceSearch)
                .padding(10)
                .style(style::input),
            scroll(list).height(Length::Fill),
            secondary_button("Add a service", Some(Msg::OpenAddService)),
        ]
        .spacing(12)
        .height(Length::Fill),
    )
    .padding(12)
    .width(300)
    .height(Length::Fill)
    .style(style::card);

    let detail: El<'_> = match model
        .selected_service
        .as_deref()
        .and_then(|id| model.service(id))
    {
        Some(service) => service_detail(model, service),
        None => container(muted("Pick a service on the left.").size(14))
            .padding(24)
            .into(),
    };
    let both = row![left, detail].spacing(16).height(Length::Fill);
    match &model.services_problem {
        Some(problem) => column![text(problem).size(13).style(style::toned(Tone::Warn)), both]
            .spacing(10)
            .into(),
        None => both.into(),
    }
}

fn sign_in_sentence(how: SignInHow) -> &'static str {
    match how {
        SignInHow::Browser => "You sign in on the service's own page in your browser.",
        SignInHow::DeviceCode => "You type a short code in at the service's website.",
        SignInHow::None => "Nexus has no address for this service and never contacts it.",
    }
}

fn service_detail<'a>(model: &'a Model, service: &'a ServiceInfo) -> El<'a> {
    let mut accounts = column![].spacing(10);
    let mut any = false;
    for account in model.accounts_of(&service.id) {
        any = true;
        accounts = accounts.push(account_card(account));
    }
    if !any {
        accounts = accounts
            .push(muted("No accounts yet. Add one to let agents use this service.").size(14));
    }
    let add: El<'_> = match &service.unavailable {
        None => primary_button(
            "Add account",
            Some(Msg::OpenAdd {
                service_id: service.id.clone(),
                existing: None,
            }),
        )
        .into(),
        Some(reason) => column![
            primary_button("Add account", None),
            text(reason).size(13).style(style::toned(Tone::Warn)),
        ]
        .spacing(8)
        .into(),
    };
    let mut body = column![
        title(&service.name),
        text(match &service.host {
            Some(host) => format!("{host} · {}", sign_in_sentence(service.how)),
            None => sign_in_sentence(service.how).to_string(),
        })
        .size(14)
        .style(style::muted),
    ]
    .spacing(6);
    if service.custom {
        body = body.push(
            text("You added this service. Nexus treats it like every other one: agents can only read through it unless you switch an account to safe writes.")
                .size(13)
                .style(style::muted),
        );
    }
    if let Some(error) = &model.accounts_error {
        body = body.push(
            text(format!("Could not read the account list: {error}"))
                .size(13)
                .style(style::toned(Tone::Bad)),
        );
    }
    body = body
        .push(Space::new().height(8))
        .push(heading("Accounts"))
        .push(accounts)
        .push(Space::new().height(4))
        .push(add);
    if service.custom {
        body = body.push(Space::new().height(8)).push(
            button(text("Remove this service").size(13).font(style::MEDIUM))
                .padding([6, 14])
                .on_press(Msg::AskRemoveService(service.id.clone()))
                .style(style::danger),
        );
    }
    container(scroll(body).height(Length::Fill))
        .padding(22)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(style::card)
        .into()
}

fn account_card(account: &Account) -> El<'_> {
    let (service, label) = (account.service.clone(), account.label.clone());
    let safe = account.mode == Mode::SafeWrites;
    let explain = match account.mode {
        Mode::ReadOnly => "Read-only: agents can look, but nothing can be changed.",
        Mode::SafeWrites => {
            "Safe writes: agents may make changes the service calls non-destructive."
        }
    };
    let (svc2, lbl2) = (account.service.clone(), account.label.clone());
    // The warning chip is there whenever agents may change things through this account.
    let writes_on: El<'_> = if safe {
        pill_label("Writes on", Tone::Warn)
    } else {
        Space::new().into()
    };
    container(
        column![
            row![
                text(&account.label).size(14).font(style::MEDIUM),
                writes_on,
                Space::new().width(Length::Fill),
                container(
                    toggler(safe)
                        .label("Safe writes")
                        .text_size(13)
                        .style(style::switch)
                        .on_toggle(move |_| Msg::ToggleMode {
                            service: service.clone(),
                            label: label.clone(),
                        })
                )
                .id(mode_toggle_id(&account.service, &account.label)),
            ]
            .align_y(Vertical::Center)
            .spacing(10),
            text(explain).size(13).style(style::muted),
            row![
                Space::new().width(Length::Fill),
                small_button(
                    "Sign in again",
                    Msg::OpenAdd {
                        service_id: account.service.clone(),
                        existing: Some(account.label.clone()),
                    }
                ),
                button(text("Remove").size(13).font(style::MEDIUM))
                    .padding([6, 14])
                    .on_press(Msg::AskRemove {
                        service: svc2,
                        label: lbl2,
                    })
                    .style(style::danger),
            ]
            .spacing(8),
        ]
        .spacing(8),
    )
    .padding(14)
    .width(Length::Fill)
    .style(style::inset)
    .into()
}

// ---- activity ------------------------------------------------------------------------

fn filter_button(label: &str, filter: AuditFilter, current: AuditFilter) -> El<'_> {
    button(text(label).size(13).font(style::MEDIUM))
        .padding([6, 16])
        .on_press(Msg::SetAuditFilter(filter))
        .style(style::segment(filter == current))
        .into()
}

fn verdict_pill(verdict: Verdict) -> El<'static> {
    match verdict {
        Verdict::Allow => pill_label("Allowed", Tone::Good),
        Verdict::Block => pill_label("Blocked", Tone::Bad),
    }
}

/// The pill for an audit line. A check (an agent asking whether it may) is not a decision
/// that something ran, so it does not say "Allowed".
fn entry_pill(e: &nexus_core::audit::AuditEntry) -> El<'static> {
    if e.check {
        pill_label("Checked", Tone::Neutral)
    } else {
        verdict_pill(e.decision)
    }
}

/// The width of the Time and Decision columns of the Activity list.
const TIME_WIDTH: f32 = 146.0;
const DECISION_WIDTH: f32 = 164.0;

/// The decision chip, and the "Writes on" chip beside it when the line was a write that went
/// through because its account is on safe-writes.
fn decision_chips(e: &nexus_core::audit::AuditEntry) -> El<'_> {
    let mut chips = row![entry_pill(e)].spacing(6).align_y(Vertical::Center);
    if allowed_by_safe_writes(e) {
        chips = chips.push(pill_label("Writes on", Tone::Warn));
    }
    chips.into()
}

fn activity(model: &Model) -> El<'_> {
    let rows = visible_activity(model);
    let total = rows.len();
    let header = row![
        title("Activity"),
        Space::new().width(Length::Fill),
        small_button("Refresh", Msg::Refresh),
    ]
    .align_y(Vertical::Center);
    let controls = row![
        segmented(vec![
            filter_button("All", AuditFilter::All, model.audit_filter),
            filter_button("Allowed", AuditFilter::Allowed, model.audit_filter),
            filter_button("Blocked", AuditFilter::Blocked, model.audit_filter),
        ]),
        text_input(
            "Search agent, service, account, operation or reason",
            &model.audit_search
        )
        .id("activity-search")
        .on_input(Msg::AuditSearch)
        .padding(8)
        .style(style::input),
    ]
    .spacing(10)
    .align_y(Vertical::Center);

    let mut list = column![].spacing(2);
    if rows.is_empty() {
        let message = if model.audit.is_empty() {
            "Nothing yet. When an agent calls Nexus, each decision is listed here."
        } else {
            "No lines match the filter and search."
        };
        list = list.push(container(muted(message).size(14)).padding(14));
    }
    for activity_row in rows.iter().take(ACTIVITY_ROWS) {
        let e = activity_row.entry;
        let selected = model.selected_audit == Some(activity_row.index);
        // The operation, then one muted line: who asked, through which account, and why.
        // Both are clipped to the row; the whole reason is in the detail below on selection.
        let what = column![
            container(
                text(&e.operation)
                    .size(13)
                    .font(style::MEDIUM)
                    .wrapping(Wrapping::None)
            )
            .width(Length::Fill)
            .clip(true),
            container(
                text(activity_subline(e))
                    .size(12)
                    .style(style::muted)
                    .wrapping(Wrapping::None)
            )
            .width(Length::Fill)
            .clip(true),
        ]
        .spacing(2)
        .width(Length::Fill);
        let cells = row![
            text(short_time(&e.ts))
                .size(13)
                .width(TIME_WIDTH)
                .wrapping(Wrapping::None),
            container(decision_chips(e)).width(DECISION_WIDTH),
            what,
        ]
        .spacing(10)
        .align_y(Vertical::Center);
        list = list.push(
            button(cells)
                .width(Length::Fill)
                .padding([8, 12])
                .on_press(Msg::SelectAudit(if selected {
                    None
                } else {
                    Some(activity_row.index)
                }))
                .style(style::flat(selected)),
        );
    }
    let heading = row![
        text("Time (UTC)").size(12).width(TIME_WIDTH),
        text("Decision").size(12).width(DECISION_WIDTH),
        text("Operation").size(12).width(Length::Fill),
    ]
    .spacing(10)
    .padding([0, 12]);
    let table = container(
        column![
            container(heading).style(|t: &iced::Theme| iced::widget::container::Style {
                text_color: Some(style::colors(t).muted),
                ..Default::default()
            }),
            scroll(list).height(Length::Fill),
        ]
        .spacing(6),
    )
    .padding([12, 8])
    .width(Length::Fill)
    .height(Length::Fill)
    .style(style::card);
    let mut page = column![
        header,
        controls,
        text(count_line(model, total)).size(13).style(style::muted),
        table,
    ]
    .spacing(10)
    .height(Length::Fill);
    if let Some(index) = model.selected_audit
        && let Some(e) = model.audit.get(index)
    {
        page = page.push(audit_detail(e));
    }
    page.into()
}

fn count_line(model: &Model, shown: usize) -> String {
    let total = model.audit.len();
    if shown > ACTIVITY_ROWS {
        format!("Showing the newest {ACTIVITY_ROWS} of {shown} matching lines ({total} loaded).")
    } else if shown == total {
        format!(
            "{total} decision{} loaded.",
            if total == 1 { "" } else { "s" }
        )
    } else {
        format!("{shown} of {total} decisions match.")
    }
}

fn audit_detail(e: &nexus_core::audit::AuditEntry) -> El<'_> {
    let account = e.account.as_deref().unwrap_or("(none)");
    container(
        column![
            row![
                decision_chips(e),
                text(format!("{} UTC", short_time(&e.ts))).size(13),
                Space::new().width(Length::Fill),
                small_button("Close", Msg::SelectAudit(None)),
            ]
            .spacing(12)
            .align_y(Vertical::Center),
            text(if e.check {
                format!(
                    "{} asked whether it may run {} on {} (account {account}). This was only a check: nothing was run.",
                    e.agent, e.operation, e.service
                )
            } else {
                format!(
                    "{} asked {} (account {account}) to run {}.",
                    e.agent, e.service, e.operation
                )
            })
            .size(14),
            text("Reason").size(12).style(style::muted),
            text(&e.reason).size(14),
        ]
        .spacing(6),
    )
    .padding(14)
    .width(Length::Fill)
    .style(style::card)
    .into()
}

// ---- agents --------------------------------------------------------------------------

fn server_card(model: &Model) -> El<'_> {
    let (tone, label) = server_tone(&model.server);
    let detail = match &model.server {
        ServerStatus::Running { port, .. } => {
            format!(
                "Listening on 127.0.0.1:{port}. Agents reach Nexus even when this window is closed."
            )
        }
        ServerStatus::Stopped { port, .. } => format!("Nothing answers on 127.0.0.1:{port}."),
        ServerStatus::NotSetUp => "The server has not run on this computer yet.".to_string(),
        ServerStatus::Unreadable(why) => why.clone(),
        ServerStatus::Unknown => "Looking…".to_string(),
    };
    let mut col = column![
        row![dot(tone), text(label).size(16).font(style::MEDIUM)]
            .spacing(10)
            .align_y(Vertical::Center),
        text(detail).size(14).style(style::muted),
    ]
    .spacing(8);
    if let Some(url) = model.server.url() {
        col = col.push(
            row![
                text("Address").size(13).width(90).style(style::muted),
                text(url).size(13).font(Font::MONOSPACE),
            ]
            .spacing(8),
        );
    }
    if let Some(token) = model.server.token() {
        // A real masked field: the access token is never drawn as text.
        col = col.push(
            row![
                text("Access token").size(13).width(90).style(style::muted),
                text_input("", token.expose())
                    .secure(true)
                    .padding(6)
                    .style(style::input)
                    .width(260),
                small_button("Copy", Msg::CopyToken),
            ]
            .spacing(8)
            .align_y(Vertical::Center),
        );
    }
    col = col.push(service_controls(model));
    container(col)
        .padding(18)
        .width(Length::Fill)
        .style(style::card)
        .into()
}

/// What the login service is doing, and the buttons to change it.
fn service_controls(model: &Model) -> El<'_> {
    let busy = model.service_busy;
    let button_for = |label: &'static str, action: ServiceAction, primary: bool| -> El<'_> {
        let shown = if busy == Some(action) {
            "Working…"
        } else {
            label
        };
        let msg = busy.is_none().then_some(Msg::ServiceDo(action));
        if primary {
            primary_button(shown, msg).into()
        } else {
            secondary_button(shown, msg).into()
        }
    };
    match &model.service {
        None => muted("Checking the login service…").into(),
        Some(ServiceState::Unavailable(why)) => {
            text(why).size(13).style(style::toned(Tone::Warn)).into()
        }
        Some(ServiceState::NotRegistered) => column![
            muted(
                "Not set to start when you log in. Nexus can set that up and start the server now."
            ),
            button_for("Set up the Nexus server", ServiceAction::SetUp, true),
        ]
        .spacing(8)
        .into(),
        Some(ServiceState::Registered {
            running,
            up_to_date,
        }) => {
            let line = match (*running, model.server.is_running()) {
                (true, _) => "Starts when you log in, and is running now.",
                (false, true) => {
                    "Starts when you log in. The server is running now, but it was not started by this service."
                }
                (false, false) => "Starts when you log in. It is stopped now.",
            };
            let mut col = column![muted(line)].spacing(8);
            let mut buttons = row![].spacing(8);
            buttons = buttons.push(if *running {
                button_for("Stop", ServiceAction::Stop, false)
            } else {
                button_for("Start", ServiceAction::Start, true)
            });
            if !up_to_date {
                col = col.push(
                    text(
                        "The login service was set up for a different copy of Nexus than this one.",
                    )
                    .size(13)
                    .style(style::toned(Tone::Warn)),
                );
                buttons = buttons.push(button_for("Use this copy", ServiceAction::Update, false));
            }
            col.push(buttons).into()
        }
    }
}

fn connection_pill(state: &ConnState) -> El<'static> {
    match state {
        ConnState::Connected => pill_label("Connected", Tone::Good),
        ConnState::NeedsUpdate => pill_label("Needs update", Tone::Warn),
        ConnState::Elsewhere { .. } => pill_label("Points elsewhere", Tone::Warn),
        ConnState::CannotEdit { .. } => pill_label("Can't edit", Tone::Bad),
        ConnState::NotConnected | ConnState::Unknown => pill_label("Not connected", Tone::Neutral),
    }
}

/// The chip that opens or closes the list of projects with their own `nexus` entry.
fn overrides_chip(agent: AgentId, count: usize) -> El<'static> {
    button(
        text(overrides_chip_text(count))
            .size(12)
            .font(style::MEDIUM),
    )
    .padding([3, 10])
    .on_press(Msg::ToggleOverrides(agent))
    .style(style::chip_button(Tone::Warn))
    .into()
}

fn agents(model: &Model) -> El<'_> {
    let header = row![
        title("Agents"),
        Space::new().width(Length::Fill),
        small_button("Refresh", Msg::Refresh),
    ]
    .align_y(Vertical::Center);
    let mut list = column![].spacing(10);
    for agent in agent_rows(model) {
        let open = model.connect_agent == Some(agent.id);
        let status = if agent.installed {
            pill_label("Found", Tone::Neutral)
        } else {
            pill_label("Not found", Tone::Neutral)
        };
        let id = agent.id;
        let conn = &agent.connection;
        let mut buttons = row![].spacing(8).align_y(Vertical::Center);
        match &conn.state {
            ConnState::Connected => {
                buttons = buttons.push(small_button("Disconnect", Msg::DisconnectAgent(id)));
            }
            ConnState::NeedsUpdate => {
                buttons = buttons
                    .push(primary_button("Update", Some(Msg::ConnectAgent(id))))
                    .push(small_button("Disconnect", Msg::DisconnectAgent(id)));
            }
            ConnState::Elsewhere { .. } => {
                buttons = buttons.push(primary_button("Replace…", Some(Msg::ConnectAgent(id))));
            }
            ConnState::CannotEdit { .. } => {}
            ConnState::NotConnected | ConnState::Unknown => {
                buttons = buttons.push(primary_button("Connect", Some(Msg::ConnectAgent(id))));
            }
        }
        buttons = buttons.push(if open {
            small_button("Hide settings", Msg::ShowConnect(None))
        } else {
            small_button("Settings", Msg::ShowConnect(Some(id)))
        });
        let mut info = column![
            row![
                text(id.name()).size(16).font(style::MEDIUM),
                status,
                connection_pill(&conn.state)
            ]
            .spacing(10)
            .align_y(Vertical::Center),
            text(agent.found).size(12).style(style::muted),
            text(call_text(&agent.summary)).size(13),
        ]
        .spacing(3)
        .width(Length::Fill);
        match &conn.state {
            ConnState::Elsewhere { what } => {
                info = info.push(
                    text(format!(
                        "A server named nexus is already set up here and points at {what}. That is probably the old Nexus."
                    ))
                    .size(12)
                    .style(style::toned(Tone::Warn)),
                );
            }
            ConnState::CannotEdit { why } => {
                info = info.push(text(why.clone()).size(12).style(style::toned(Tone::Bad)));
            }
            _ => {}
        }
        if conn.project_entries > 0 {
            // One warning chip instead of a paragraph; it opens the explanation and the
            // folders (names of folders only, as `overrides_text` has always shown them).
            info = info.push(overrides_chip(id, conn.project_entries));
            if model.overrides_open.contains(&id) {
                info = info.push(
                    text(crate::agents::overrides_text(
                        conn.project_entries,
                        &conn.project_folders,
                    ))
                    .size(12)
                    .style(style::muted),
                );
            }
        }
        if !conn.file.is_empty() {
            info = info.push(muted(format!("Settings file: {}", conn.file)));
        }
        if id == AgentId::Cursor {
            info = info.push(text(CURSOR_NOTE).size(12).style(style::muted));
        }
        let mut card =
            column![row![info, buttons].align_y(Vertical::Center).spacing(12),].spacing(10);
        if open {
            card = card.push(connect_panel(model, agent.id));
        }
        list = list.push(
            container(card)
                .padding(14)
                .width(Length::Fill)
                .style(style::card),
        );
    }
    column![
        header,
        scroll(column![server_card(model), list, notice_room(model)].spacing(14))
            .height(Length::Fill),
    ]
    .spacing(12)
    .height(Length::Fill)
    .into()
}

fn connect_panel(model: &Model, agent: AgentId) -> El<'_> {
    let Some(shown) = crate::model::shown_snippet(model, agent) else {
        return container(
            text("Set up the server first (see above); the settings need its address and token.")
                .size(14),
        )
        .padding(12)
        .style(style::inset)
        .into();
    };
    let mut col = column![
        text(format!(
            "The Connect button writes this into {}",
            shown.file
        ))
        .size(13),
        container(text(shown.body).size(12).font(Font::MONOSPACE))
            .padding(12)
            .width(Length::Fill)
            .style(style::inset),
    ]
    .spacing(8);
    if let Some(note) = shown.note {
        col = col.push(text(note).size(12).style(style::muted));
    }
    col.push(
        row![
            small_button("Copy settings", Msg::CopySnippet(agent)),
            text("The copy includes your access token; the picture above does not.")
                .size(12)
                .style(style::muted),
        ]
        .spacing(10)
        .align_y(Vertical::Center),
    )
    .push(
        text("Use this if Connect cannot edit the file (for example, it has comments in it).")
            .size(12)
            .style(style::muted),
    )
    .into()
}

// ---- settings ------------------------------------------------------------------------

fn theme_button(pref: ThemePref, current: ThemePref) -> El<'static> {
    button(text(pref.label()).size(13).font(style::MEDIUM))
        .padding([6, 16])
        .on_press(Msg::SetTheme(pref))
        .style(style::segment(pref == current))
        .into()
}

/// Whether a newer Nexus exists. Nothing is asked until the button is pressed, and a newer
/// version is only ever shown with a link: M5 downloads and installs nothing.
fn updates_card(model: &Model) -> El<'_> {
    let checking = model.updates == UpdateState::Checking;
    let outcome: El<'_> = match &model.updates {
        UpdateState::Idle | UpdateState::Checking => Space::new().into(),
        UpdateState::Failed(why) => text(why).size(13).style(style::toned(Tone::Warn)).into(),
        UpdateState::Done(UpdateCheck::NotConfigured) => muted(
            "Update checking is not switched on in this build yet: it has no release channel to ask.",
        )
        .size(13)
        .into(),
        UpdateState::Done(UpdateCheck::UpToDate) => {
            muted("You have the newest version.").size(13).into()
        }
        UpdateState::Done(UpdateCheck::Available(release)) => column![
            text(format!("Nexus {} is available.", release.version)).size(14),
            if release.notes.is_empty() {
                Element::from(Space::new())
            } else {
                text(release.notes.clone()).size(13).style(style::muted).into()
            },
            primary_button("Open the download page", Some(Msg::OpenReleasePage)),
            muted("Nexus does not download or install it for you. The page opens in your browser.")
                .size(12),
        ]
        .spacing(6)
        .into(),
    };
    container(
        column![
            heading("Updates"),
            text(format!("This is Nexus {}.", crate::update::CURRENT_VERSION))
                .size(13)
                .style(style::muted),
            secondary_button(
                if checking {
                    "Checking…"
                } else {
                    "Check for updates"
                },
                (!checking).then_some(Msg::CheckUpdates),
            ),
            outcome,
        ]
        .spacing(8),
    )
    .padding(18)
    .width(Length::Fill)
    .style(style::card)
    .into()
}

/// The notice floats over the bottom of the page. While one is showing, the end of a
/// scrolling page gets this much empty room, so the last card can be scrolled clear of it.
/// It adds to the end of the content, so nothing above it moves.
fn notice_room(model: &Model) -> El<'_> {
    Space::new()
        .height(if model.notice.is_some() { 96 } else { 0 })
        .into()
}

fn settings(model: &Model) -> El<'_> {
    let theme = segmented(
        ThemePref::ALL
            .iter()
            .map(|&p| theme_button(p, model.prefs.theme))
            .collect(),
    );
    let body = column![
        title("Settings"),
        container(
            column![
                heading("Appearance"),
                theme,
            ]
            .spacing(10)
        )
        .padding(18)
        .width(Length::Fill)
        .style(style::card),
        container(
            column![
                heading("Nexus folder"),
                text("Accounts, modes and the activity log live here. Sign-in tokens are not in it: they are in your system keychain.")
                    .size(13)
                    .style(style::muted),
                row![
                    text_input("", &model.config_dir)
                        .padding(8)
                        .style(style::input)
                        .width(Length::Fill),
                    small_button("Copy path", Msg::CopyConfigPath),
                ]
                .spacing(8)
                .align_y(Vertical::Center),
            ]
            .spacing(8)
        )
        .padding(18)
        .width(Length::Fill)
        .style(style::card),
        container(
            column![
                heading("Login service"),
                text("The Nexus server runs as a login service, so agents work with this window closed.")
                    .size(13)
                    .style(style::muted),
                service_controls(model),
                match &model.service {
                    Some(ServiceState::Registered { .. }) => Element::from(secondary_button(
                        "Remove from login",
                        model.service_busy.is_none().then_some(Msg::ServiceDo(ServiceAction::Remove)),
                    )),
                    _ => Element::from(Space::new()),
                },
            ]
            .spacing(8)
        )
        .padding(18)
        .width(Length::Fill)
        .style(style::card),
        updates_card(model),
        container(
            column![
                heading("Reset"),
                text("Remove every account, its saved sign-in and the activity log, and start over.")
                    .size(13)
                    .style(style::muted),
                button(text("Reset Nexus…").size(14).font(style::MEDIUM))
                    .padding([8, 18])
                    .on_press(Msg::AskReset)
                    .style(style::danger),
            ]
            .spacing(8)
        )
        .padding(18)
        .width(Length::Fill)
        .style(style::card),
        muted(format!("Nexus {}", env!("CARGO_PKG_VERSION"))),
        notice_room(model),
    ]
    .spacing(14);
    scroll(body).height(Length::Fill).into()
}

// ---- first run -----------------------------------------------------------------------

fn first_run(model: &Model) -> El<'_> {
    let (tone, label) = server_tone(&model.server);
    let server = column![
        heading("1. The Nexus server"),
        row![dot(tone), text(label).size(14)]
            .spacing(8)
            .align_y(Vertical::Center),
        text(
            "Agents talk to a small server on this computer. Nexus can start it now and every time you log in, so agents keep working when this window is closed."
        )
        .size(13)
        .style(style::muted),
        service_controls(model),
    ]
    .spacing(8);

    let mut agents = column![
        heading("2. Your agents"),
        text("Tick the ones you use. When you finish, Nexus adds itself to their settings (a backup of each file is kept). You can connect or disconnect any of them later in Agents.")
            .size(13)
            .style(style::muted),
    ]
    .spacing(8);
    for detected in &model.agents {
        let id = detected.id;
        let label = if detected.installed {
            format!("{} (found)", id.name())
        } else {
            id.name().to_string()
        };
        agents = agents.push(
            checkbox(model.first_run_agents.contains(&id))
                .label(label)
                .style(style::check)
                .on_toggle(move |_| Msg::FirstRunToggleAgent(id)),
        );
    }

    let choices: Vec<Choice> = model
        .services
        .iter()
        .filter(|s| s.unavailable.is_none())
        .map(|s| Choice {
            id: s.id.clone(),
            name: s.name.clone(),
        })
        .collect();
    let picked = model
        .selected_service
        .as_ref()
        .and_then(|id| choices.iter().find(|c| &c.id == id).cloned());
    let add_msg = picked.as_ref().map(|c| Msg::OpenAdd {
        service_id: c.id.clone(),
        existing: None,
    });
    let have = model.accounts.len();
    let account = column![
        heading("3. Your first account"),
        text(if have == 0 {
            "Add an account to a service so agents have something to use.".to_string()
        } else {
            format!(
                "{} added. You can add more later in Services.",
                account_count_text(have)
            )
        })
        .size(13)
        .style(style::muted),
        row![
            pick_list(choices, picked, |c: Choice| Msg::SelectService(c.id))
                .placeholder("Choose a service")
                .padding(9)
                .style(style::pick)
                .menu_style(style::pick_menu)
                .width(240),
            primary_button("Add account", add_msg),
        ]
        .spacing(10)
        .align_y(Vertical::Center),
    ]
    .spacing(8);

    let card = container(
        column![
            column![
                text("Welcome to Nexus").size(24).font(style::MEDIUM),
                text("Agents use your accounts through Nexus, and never hold a key.")
                    .size(14)
                    .style(style::muted),
            ]
            .spacing(4),
            server,
            agents,
            account,
            row![
                Space::new().width(Length::Fill),
                primary_button(
                    if have == 0 { "Skip for now" } else { "Finish" },
                    Some(Msg::FirstRunFinish)
                ),
            ],
        ]
        .spacing(20),
    )
    .padding(28)
    .width(640)
    .style(style::card);
    scroll(center(card).width(Length::Fill))
        .height(Length::Fill)
        .into()
}

// ---- dialogs -------------------------------------------------------------------------

/// The open dialog, if any, and what clicking outside it does.
fn dialog(model: &Model, now: u64) -> Option<(El<'_>, Option<Msg>)> {
    match model.dialog.as_ref()? {
        Dialog::Add(add) => {
            let in_flight = !matches!(add.phase, AddPhase::Form);
            let dismiss = if in_flight {
                None
            } else {
                Some(Msg::CloseDialog)
            };
            Some((add_dialog(model, add, now), dismiss))
        }
        Dialog::ConfirmRemove {
            service_name,
            label,
            service,
        } => Some((
            confirm_remove(service_name, service, label),
            Some(Msg::CloseDialog),
        )),
        Dialog::AddService(form) => {
            let dismiss = if form.busy {
                None
            } else {
                Some(Msg::CloseDialog)
            };
            Some((add_service_dialog(form), dismiss))
        }
        Dialog::ConfirmRemoveService { name, accounts, .. } => Some((
            confirm_remove_service(name, *accounts),
            Some(Msg::CloseDialog),
        )),
        Dialog::ConfirmReset => Some((confirm_reset(model), Some(Msg::CloseDialog))),
        Dialog::ConfirmReplace { agent, what, file } => {
            Some((confirm_replace(*agent, what, file), Some(Msg::CloseDialog)))
        }
    }
}

fn dialog_card<'a>(content: impl Into<El<'a>>) -> El<'a> {
    container(content)
        .padding(24)
        .width(460)
        .style(style::dialog)
        .into()
}

fn countdown(seconds: u64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn add_dialog<'a>(model: &'a Model, add: &'a AddDialog, now: u64) -> El<'a> {
    let service = model.service_name(&add.service_id);
    let how = model.service(&add.service_id).map(|s| s.how);
    match &add.phase {
        AddPhase::Form => {
            let heading = if add.existing {
                format!("Sign in again to {}", add.label)
            } else {
                format!("Add a {service} account")
            };
            let hint = match how {
                Some(SignInHow::DeviceCode) => format!(
                    "Nexus shows you a short code to type in at {service}'s website. Nexus never sees your password."
                ),
                _ => format!(
                    "Nexus opens {service}'s own sign-in page in your browser. Nexus never sees your password."
                ),
            };
            let mut col = column![dialog_title(heading)].spacing(10);
            if !add.existing {
                col = col
                    .push(
                        text("Name this account. Agents will ask for it by this name, for example Work or Personal.")
                            .size(13)
                            .style(style::muted),
                    )
                    .push(
                        text_input("Account name", &add.label)
                            .id(ADD_LABEL_ID)
                            .on_input(Msg::AddLabel)
                            .on_submit(Msg::AddSubmit)
                            .padding(10)
                            .style(style::input),
                    );
            }
            col = col.push(text(hint).size(13).style(style::muted));
            if let Some(error) = &add.error {
                col = col.push(text(error).size(14).style(style::toned(Tone::Bad)));
            }
            col = col.push(
                row![
                    Space::new().width(Length::Fill),
                    secondary_button("Cancel", Some(Msg::CloseDialog)),
                    primary_button(
                        if how == Some(SignInHow::DeviceCode) {
                            "Get code"
                        } else {
                            "Continue in browser"
                        },
                        Some(Msg::AddSubmit)
                    ),
                ]
                .spacing(8),
            );
            dialog_card(col)
        }
        AddPhase::Starting { .. } => dialog_card(
            column![
                dialog_title(format!("Contacting {service}…")),
                text("Finding the sign-in page. This takes a few seconds.")
                    .size(13)
                    .style(style::muted),
                row![
                    Space::new().width(Length::Fill),
                    secondary_button("Cancel", Some(Msg::CancelSignIn)),
                ],
            ]
            .spacing(10),
        ),
        AddPhase::Waiting { flow, deadline, .. } => {
            let left = deadline.saturating_sub(now);
            let clock = text(format!("Gives up in {}", countdown(left)))
                .size(13)
                .style(style::muted);
            match flow {
                Flow::Browser { .. } => dialog_card(
                    column![
                        dialog_title(format!("Waiting for {service}…")),
                        text("Finish signing in in your browser, then come back. Nexus opened the page for you.")
                            .size(14),
                        text("No browser, or it opened the wrong one? Copy the link and paste it into the browser you want.")
                            .size(13)
                            .style(style::muted),
                        clock,
                        row![
                            Space::new().width(Length::Fill),
                            secondary_button("Copy link", Some(Msg::CopyLink)),
                            secondary_button("Open again", Some(Msg::OpenLinkAgain)),
                            secondary_button("Cancel", Some(Msg::CancelSignIn)),
                        ]
                        .spacing(8),
                    ]
                    .spacing(10),
                ),
                Flow::Device { user_code, uri } => dialog_card(
                    column![
                        dialog_title(format!("Enter this code at {service}")),
                        container(
                            text(user_code.expose())
                                .size(34)
                                .font(Font::MONOSPACE)
                        )
                        .padding([12, 20])
                        .width(Length::Fill)
                        .align_x(iced::alignment::Horizontal::Center)
                        .style(style::inset),
                        text(format!("Type it in at {uri}. Nexus opened the page for you."))
                            .size(13)
                            .style(style::muted),
                        clock,
                        row![
                            Space::new().width(Length::Fill),
                            secondary_button("Copy code", Some(Msg::CopyCode)),
                            secondary_button("Open page", Some(Msg::OpenLinkAgain)),
                            secondary_button("Cancel", Some(Msg::CancelSignIn)),
                        ]
                        .spacing(8),
                    ]
                    .spacing(10),
                ),
            }
        }
    }
}

fn confirm_remove<'a>(service_name: &'a str, _service: &'a str, label: &'a str) -> El<'a> {
    dialog_card(
        column![
            dialog_title(format!("Remove {label} from {service_name}?")),
            text(
                "Nexus forgets this account and deletes its saved sign-in from your system keychain. Agents that name it will be told it does not exist."
            )
            .size(14),
            text(format!(
                "This does not sign you out on {service_name}'s website."
            ))
            .size(13)
            .style(style::muted),
            row![
                Space::new().width(Length::Fill),
                secondary_button("Cancel", Some(Msg::CloseDialog)),
                button(text("Remove account").size(14).font(style::MEDIUM))
                    .padding([8, 18])
                    .on_press(Msg::ConfirmRemove)
                    .style(style::danger_solid),
            ]
            .spacing(8),
        ]
        .spacing(10),
    )
}

fn add_service_dialog(form: &AddServiceDialog) -> El<'_> {
    let mut name = text_input("Name, for example Acme Tools", &form.name)
        .id(SERVICE_NAME_ID)
        .padding(10)
        .style(style::input);
    let mut url = text_input("https://mcp.example.com/mcp", &form.url)
        .id(SERVICE_URL_ID)
        .padding(10)
        .style(style::input);
    if !form.busy {
        name = name
            .on_input(Msg::ServiceNameInput)
            .on_submit(Msg::AddServiceSubmit);
        url = url
            .on_input(Msg::ServiceUrlInput)
            .on_submit(Msg::AddServiceSubmit);
    }
    let mut col = column![
        dialog_title("Add a service"),
        text("Give the service a name and the web address of its MCP server. Nexus will sign in to it on its own page, the same way as the built-in services, and holds it to the same read-only rule.")
            .size(13)
            .style(style::muted),
        name,
        url,
        text("The address must start with https:// and be on the public internet. Nexus never contacts a service you did not add, and an agent cannot add one.")
            .size(13)
            .style(style::muted),
    ]
    .spacing(10);
    if let Some(error) = &form.error {
        col = col.push(text(error).size(14).style(style::toned(Tone::Bad)));
    }
    col = col.push(
        row![
            Space::new().width(Length::Fill),
            secondary_button(
                "Cancel",
                if form.busy {
                    None
                } else {
                    Some(Msg::CloseDialog)
                }
            ),
            primary_button(
                if form.busy {
                    "Adding…"
                } else {
                    "Add service"
                },
                if form.busy {
                    None
                } else {
                    Some(Msg::AddServiceSubmit)
                }
            ),
        ]
        .spacing(8),
    );
    dialog_card(col)
}

fn confirm_remove_service(name: &str, accounts: usize) -> El<'_> {
    dialog_card(
        column![
            dialog_title(format!("Remove {name}?")),
            text(format!(
                "{name} has {}. Removing the service removes each of them first: Nexus forgets the account and deletes its saved sign-in from your system keychain. Agents that name them will be told they do not exist.",
                account_count_text(accounts).to_lowercase()
            ))
            .size(14),
            text(format!("This does not sign you out on {name}'s website."))
                .size(13)
                .style(style::muted),
            row![
                Space::new().width(Length::Fill),
                secondary_button("Cancel", Some(Msg::CloseDialog)),
                button(text("Remove service").size(14).font(style::MEDIUM))
                    .padding([8, 18])
                    .on_press(Msg::ConfirmRemoveService)
                    .style(style::danger_solid),
            ]
            .spacing(8),
        ]
        .spacing(10),
    )
}

fn confirm_replace<'a>(agent: AgentId, what: &'a str, file: &'a str) -> El<'a> {
    dialog_card(
        column![
            dialog_title(format!("Replace the nexus server in {}?", agent.name())),
            text(format!(
                "{}'s settings already have a server named nexus that points at {what}. That is probably the old Nexus.",
                agent.name()
            ))
            .size(14),
            text(format!(
                "Nexus saves a copy of {file} next to it, then replaces only that one entry. Nothing else in the file changes."
            ))
            .size(13)
            .style(style::muted),
            row![
                Space::new().width(Length::Fill),
                secondary_button("Cancel", Some(Msg::CloseDialog)),
                primary_button("Replace it", Some(Msg::ConfirmReplace)),
            ]
            .spacing(8),
        ]
        .spacing(10),
    )
}

fn confirm_reset(model: &Model) -> El<'_> {
    let accounts = model.accounts.len();
    dialog_card(
        column![
            dialog_title("Reset Nexus?"),
            text("This removes:").size(14),
            column![
                text(format!(
                    "• {} and each one's saved sign-in in your system keychain",
                    account_count_text(accounts).to_lowercase()
                ))
                .size(14),
                text("• every account's mode (read-only or safe writes)").size(14),
                text("• the activity log").size(14),
                text("• custom services, and these app settings (theme, welcome screen)").size(14),
            ]
            .spacing(4),
            text("It keeps the server's address and access token, so agents you connected keep working. Accounts cannot be recovered: you would sign in to each again.")
                .size(13)
                .style(style::muted),
            row![
                Space::new().width(Length::Fill),
                secondary_button("Cancel", Some(Msg::CloseDialog)),
                button(text("Reset Nexus").size(14).font(style::MEDIUM))
                    .padding([8, 18])
                    .on_press(Msg::ConfirmReset)
                    .style(style::danger_solid),
            ]
            .spacing(8),
        ]
        .spacing(10),
    )
}
