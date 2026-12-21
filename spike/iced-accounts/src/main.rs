//! Throwaway iced 0.14 spike: "Nexus accounts". All data is fake and in code.
//! Nothing here touches the network, the keychain, or real secrets.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use iced::alignment::Vertical;
use iced::keyboard::{self, key};
use iced::widget::{
    button, center, column, container, mouse_area, opaque, row, scrollable, stack, text,
    text_input, toggler,
};
use iced::{
    border, event, widget, Background, Color, Element, Font, Length, Size, Task, Theme,
};

static START: OnceLock<Instant> = OnceLock::new();
static BENCH: OnceLock<bool> = OnceLock::new();
static FIRST_VIEW: OnceLock<()> = OnceLock::new();

// ---------------------------------------------------------------------------
// Fake data
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Account {
    label: String,
    signed_in: bool,
    writes: bool,
}

#[derive(Debug, Clone)]
struct Service {
    name: &'static str,
    builtin: bool,
    description: &'static str,
    accounts: Vec<Account>,
}

#[derive(Debug, Clone)]
struct AuditRow {
    time: String,
    agent: &'static str,
    service: &'static str,
    account: &'static str,
    operation: &'static str,
    allowed: bool,
    reason: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Services,
    Activity,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThemeChoice {
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Allowed,
    Blocked,
}

#[derive(Debug, Clone)]
enum Overlay {
    None,
    AddAccount {
        service: usize,
        label: String,
        key: String,
        waiting: bool,
    },
    ConfirmReset,
}

fn acc(label: &str, signed_in: bool) -> Account {
    Account {
        label: label.to_string(),
        signed_in,
        writes: false,
    }
}

fn seed_services() -> Vec<Service> {
    vec![
        Service {
            name: "Supabase",
            builtin: true,
            description: "Postgres, auth and storage for app backends.",
            accounts: vec![acc("work", true), acc("personal", false)],
        },
        Service {
            name: "GitHub",
            builtin: true,
            description: "Repositories, issues and pull requests.",
            accounts: vec![acc("work", true), acc("personal", true)],
        },
        Service {
            name: "Vercel",
            builtin: false,
            description: "Preview and production deployments.",
            accounts: vec![acc("work", true), acc("side-projects", false)],
        },
        Service {
            name: "Stripe",
            builtin: false,
            description: "Payments, invoices and subscription data.",
            accounts: vec![acc("test", true), acc("live", false)],
        },
        Service {
            name: "Linear",
            builtin: false,
            description: "Issue tracking for product and engineering.",
            accounts: vec![acc("work", true), acc("personal", false)],
        },
        Service {
            name: "Notion",
            builtin: false,
            description: "Docs, wikis and project databases.",
            accounts: vec![acc("work", true), acc("personal", true)],
        },
        Service {
            name: "Sentry",
            builtin: false,
            description: "Error monitoring and performance traces.",
            accounts: vec![acc("work", false), acc("staging", true)],
        },
        Service {
            name: "Neon",
            builtin: false,
            description: "Serverless Postgres branches for development.",
            accounts: vec![acc("work", true), acc("personal", false)],
        },
        Service {
            name: "Cloudflare",
            builtin: false,
            description: "Workers, DNS and object storage.",
            accounts: vec![acc("work", true), acc("personal", true)],
        },
        Service {
            name: "Netlify",
            builtin: false,
            description: "Static site hosting and serverless functions.",
            accounts: vec![acc("work", false), acc("personal", false)],
        },
        Service {
            name: "PostHog",
            builtin: false,
            description: "Product analytics and feature flags.",
            accounts: vec![acc("work", true), acc("staging", false)],
        },
        Service {
            name: "Figma",
            builtin: false,
            description: "Design files, comments and component libraries.",
            accounts: vec![acc("work", true), acc("personal", false)],
        },
    ]
}

const AGENTS: [&str; 2] = ["claude-code", "codex"];
const SERVICE_NAMES: [&str; 12] = [
    "Supabase", "GitHub", "Vercel", "Stripe", "Linear", "Notion", "Sentry", "Neon", "Cloudflare",
    "Netlify", "PostHog", "Figma",
];
const OPERATIONS: [&str; 6] = [
    "list projects",
    "read issues",
    "create branch",
    "update deployment",
    "read secret names",
    "post comment",
];

fn seed_activity() -> Vec<AuditRow> {
    (0..40)
        .map(|i: usize| {
            let minutes = 8 * 60 + i * 7;
            let op_index = i % 6;
            // Write-like operations are blocked unless an account allows safe writes.
            let is_write = matches!(op_index, 2 | 3 | 5);
            let blocked = is_write && i % 3 != 0;
            AuditRow {
                time: format!("{:02}:{:02}", minutes / 60, minutes % 60),
                agent: AGENTS[i % 2],
                service: SERVICE_NAMES[(i * 5) % 12],
                account: if i % 3 == 0 { "work" } else { "personal" },
                operation: OPERATIONS[op_index],
                allowed: !blocked,
                reason: if blocked {
                    "Writes need Allow safe writes"
                } else if is_write {
                    "Allowed by safe-writes rule"
                } else {
                    "Read-only operation"
                },
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// State, messages, update
// ---------------------------------------------------------------------------

struct App {
    tab: Tab,
    theme: ThemeChoice,
    search: String,
    services: Vec<Service>,
    selected: usize,
    overlay: Overlay,
    log: Vec<AuditRow>,
    log_search: String,
    filter: Filter,
}

impl App {
    fn new() -> Self {
        Self {
            tab: Tab::Services,
            theme: ThemeChoice::System,
            search: String::new(),
            services: seed_services(),
            selected: 0,
            overlay: Overlay::None,
            log: seed_activity(),
            log_search: String::new(),
            filter: Filter::All,
        }
    }
}

#[derive(Debug, Clone)]
enum Message {
    TabSelected(Tab),
    ThemeChosen(ThemeChoice),
    ServiceSearch(String),
    SelectService(usize),
    ToggleWrites(usize, usize, bool),
    RemoveAccount(usize, usize),
    OpenAddAccount,
    AddLabel(String),
    AddKey(String),
    ConnectBrowser,
    CancelConnect,
    SaveAccount,
    CloseOverlay,
    LogSearch(String),
    FilterChosen(Filter),
    OpenReset,
    ConfirmReset,
    FocusNext,
    FocusPrev,
}

fn boot() -> (App, Task<Message>) {
    (App::new(), Task::none())
}

fn update(app: &mut App, message: Message) -> Task<Message> {
    match message {
        Message::TabSelected(tab) => app.tab = tab,
        Message::ThemeChosen(choice) => app.theme = choice,
        Message::ServiceSearch(value) => app.search = value,
        Message::SelectService(index) => app.selected = index,
        Message::ToggleWrites(service, account, value) => {
            if let Some(a) = app
                .services
                .get_mut(service)
                .and_then(|s| s.accounts.get_mut(account))
            {
                a.writes = value;
            }
        }
        Message::RemoveAccount(service, account) => {
            if let Some(s) = app.services.get_mut(service) {
                if account < s.accounts.len() {
                    s.accounts.remove(account);
                }
            }
        }
        Message::OpenAddAccount => {
            app.overlay = Overlay::AddAccount {
                service: app.selected,
                label: String::new(),
                key: String::new(),
                waiting: false,
            };
            return widget::operation::focus("add-label");
        }
        Message::AddLabel(value) => {
            if let Overlay::AddAccount { label, .. } = &mut app.overlay {
                *label = value;
            }
        }
        Message::AddKey(value) => {
            if let Overlay::AddAccount { key, .. } = &mut app.overlay {
                *key = value;
            }
        }
        Message::ConnectBrowser => {
            if let Overlay::AddAccount { waiting, .. } = &mut app.overlay {
                *waiting = true;
            }
        }
        Message::CancelConnect => {
            if let Overlay::AddAccount { waiting, .. } = &mut app.overlay {
                *waiting = false;
            }
        }
        Message::SaveAccount => {
            if let Overlay::AddAccount {
                service,
                label,
                key,
                ..
            } = app.overlay.clone()
            {
                let label = label.trim().to_string();
                if !label.is_empty() {
                    // The key is only checked for presence; it is never stored.
                    let signed_in = !key.trim().is_empty();
                    if let Some(s) = app.services.get_mut(service) {
                        s.accounts.push(Account {
                            label,
                            signed_in,
                            writes: false,
                        });
                    }
                    app.selected = service;
                    app.overlay = Overlay::None;
                }
            }
        }
        Message::CloseOverlay => app.overlay = Overlay::None,
        Message::LogSearch(value) => app.log_search = value,
        Message::FilterChosen(filter) => app.filter = filter,
        Message::OpenReset => app.overlay = Overlay::ConfirmReset,
        Message::ConfirmReset => {
            app.services = seed_services();
            app.log = seed_activity();
            app.selected = 0;
            app.search.clear();
            app.log_search.clear();
            app.filter = Filter::All;
            app.overlay = Overlay::None;
        }
        Message::FocusNext => return widget::operation::focus_next(),
        Message::FocusPrev => return widget::operation::focus_previous(),
    }
    Task::none()
}

fn on_event(
    event: event::Event,
    _status: event::Status,
    _window: iced::window::Id,
) -> Option<Message> {
    match event {
        event::Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(key::Named::Tab),
            modifiers,
            ..
        }) => Some(if modifiers.shift() {
            Message::FocusPrev
        } else {
            Message::FocusNext
        }),
        event::Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(key::Named::Escape),
            ..
        }) => Some(Message::CloseOverlay),
        _ => None,
    }
}

fn theme_of(app: &App) -> Option<Theme> {
    match app.theme {
        ThemeChoice::System => None,
        ThemeChoice::Light => Some(Theme::Light),
        ThemeChoice::Dark => Some(Theme::Dark),
    }
}

// ---------------------------------------------------------------------------
// Styles (all colours come from the theme's extended palette)
// ---------------------------------------------------------------------------

fn muted(t: &Theme) -> Color {
    let c = t.extended_palette().background.base.text;
    Color { a: 0.68, ..c }
}

fn page_style(t: &Theme) -> container::Style {
    let p = t.extended_palette();
    container::Style {
        text_color: Some(p.background.base.text),
        background: Some(Background::Color(p.background.base.color)),
        ..Default::default()
    }
}

fn sidebar_style(t: &Theme) -> container::Style {
    let p = t.extended_palette();
    container::Style {
        text_color: Some(p.background.base.text),
        background: Some(Background::Color(p.background.weak.color)),
        ..Default::default()
    }
}

fn card_style(t: &Theme) -> container::Style {
    let p = t.extended_palette();
    container::Style {
        text_color: Some(p.background.base.text),
        background: Some(Background::Color(p.background.weakest.color)),
        border: border::rounded(12).width(1).color(p.background.strong.color),
        ..Default::default()
    }
}

fn scrim_style(_t: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.45))),
        ..Default::default()
    }
}

fn pill_style(t: &Theme, allowed: bool) -> container::Style {
    let p = t.extended_palette();
    let (bg, fg) = if allowed {
        (p.success.base.color, p.success.base.text)
    } else {
        (p.danger.base.color, p.danger.base.text)
    };
    container::Style {
        text_color: Some(fg),
        background: Some(Background::Color(bg)),
        border: border::rounded(999),
        ..Default::default()
    }
}

fn badge_style(t: &Theme, builtin: bool) -> container::Style {
    let p = t.extended_palette();
    let (bg, fg) = if builtin {
        (p.primary.weak.color, p.primary.weak.text)
    } else {
        (p.background.strong.color, p.background.strong.text)
    };
    container::Style {
        text_color: Some(fg),
        background: Some(Background::Color(bg)),
        border: border::rounded(999),
        ..Default::default()
    }
}

fn status_color(t: &Theme, signed_in: bool) -> Color {
    let p = t.extended_palette();
    if signed_in {
        p.success.base.color
    } else {
        p.warning.base.color
    }
}

fn btn_primary(t: &Theme, status: button::Status) -> button::Style {
    let p = t.extended_palette();
    let (bg, fg) = match status {
        button::Status::Active => (p.primary.base.color, p.primary.base.text),
        button::Status::Hovered => (p.primary.strong.color, p.primary.strong.text),
        button::Status::Pressed => (p.primary.strong.color, p.primary.strong.text),
        button::Status::Disabled => (p.background.strong.color, p.background.strong.text),
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: fg,
        border: border::rounded(8),
        ..Default::default()
    }
}

fn btn_secondary(t: &Theme, status: button::Status) -> button::Style {
    let p = t.extended_palette();
    let (bg, fg) = match status {
        button::Status::Active => (p.background.weak.color, p.background.weak.text),
        button::Status::Hovered => (p.background.strong.color, p.background.strong.text),
        button::Status::Pressed => (p.background.stronger.color, p.background.stronger.text),
        button::Status::Disabled => (p.background.weak.color, p.background.weak.text),
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: fg,
        border: border::rounded(8).width(1).color(p.background.strong.color),
        ..Default::default()
    }
}

fn btn_danger(t: &Theme, status: button::Status) -> button::Style {
    let p = t.extended_palette();
    let (bg, fg) = match status {
        button::Status::Active => (p.danger.base.color, p.danger.base.text),
        button::Status::Hovered => (p.danger.strong.color, p.danger.strong.text),
        button::Status::Pressed => (p.danger.strong.color, p.danger.strong.text),
        button::Status::Disabled => (p.background.strong.color, p.background.strong.text),
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: fg,
        border: border::rounded(8),
        ..Default::default()
    }
}

/// Flat row/nav button: `selected` gets a tinted background, others are ghost buttons.
fn btn_flat(t: &Theme, status: button::Status, selected: bool) -> button::Style {
    let p = t.extended_palette();
    let base_bg = if selected {
        p.primary.weak.color
    } else {
        Color::TRANSPARENT
    };
    let (bg, fg) = match status {
        button::Status::Hovered | button::Status::Pressed if !selected => {
            (p.background.strong.color, p.background.base.text)
        }
        _ => (base_bg, if selected { p.primary.weak.text } else { p.background.base.text }),
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: fg,
        border: border::rounded(8),
        ..Default::default()
    }
}

fn input_style(t: &Theme, status: text_input::Status) -> text_input::Style {
    let p = t.extended_palette();
    let focused = matches!(status, text_input::Status::Focused { .. });
    text_input::Style {
        background: Background::Color(p.background.base.color),
        border: border::rounded(8)
            .width(if focused { 2 } else { 1 })
            .color(if focused {
                p.primary.strong.color
            } else {
                p.background.strong.color
            }),
        icon: muted(t),
        placeholder: muted(t),
        value: p.background.base.text,
        selection: p.primary.weak.color,
    }
}

// ---------------------------------------------------------------------------
// Views
// ---------------------------------------------------------------------------

fn nav_button<'a>(label: &'a str, tab: Tab, current: Tab) -> Element<'a, Message> {
    let selected = tab == current;
    button(text(label).size(15))
        .width(Length::Fill)
        .padding([10, 14])
        .on_press(Message::TabSelected(tab))
        .style(move |t, s| btn_flat(t, s, selected))
        .into()
}

fn sidebar(app: &App) -> Element<'_, Message> {
    let content = column![
        text("Nexus accounts").size(18),
        text("Local preview").size(12).color(muted(&Theme::Light)),
        column![
            nav_button("Services", Tab::Services, app.tab),
            nav_button("Activity", Tab::Activity, app.tab),
            nav_button("Settings", Tab::Settings, app.tab),
        ]
        .spacing(4),
    ]
    .spacing(18);
    container(content)
        .padding(18)
        .width(210)
        .height(Length::Fill)
        .style(sidebar_style)
        .into()
}

fn services_view(app: &App) -> Element<'_, Message> {
    let query = app.search.to_lowercase();
    let mut list = column![].spacing(6);
    for (i, s) in app.services.iter().enumerate() {
        if !query.is_empty() && !s.name.to_lowercase().contains(&query) {
            continue;
        }
        let selected = i == app.selected;
        let count = s.accounts.len();
        let count_text = if count == 1 {
            "1 account".to_string()
        } else {
            format!("{count} accounts")
        };
        let tier = if s.builtin { "Built in" } else { "Sign-in" };
        let item = row![
            column![
                text(s.name).size(15),
                text(count_text).size(12).color(muted(&Theme::Light)),
            ]
            .spacing(2),
            widget::space().width(Length::Fill),
            container(text(tier).size(11))
                .padding([3, 8])
                .style(move |t| badge_style(t, s.builtin)),
        ]
        .align_y(Vertical::Center)
        .spacing(8);
        list = list.push(
            button(item)
                .width(Length::Fill)
                .padding([10, 12])
                .on_press(Message::SelectService(i))
                .style(move |t, st| btn_flat(t, st, selected)),
        );
    }

    let left = column![
        text_input("Search services", &app.search)
            .on_input(Message::ServiceSearch)
            .padding(10)
            .style(input_style),
        scrollable(list).height(Length::Fill),
    ]
    .spacing(12)
    .width(300)
    .height(Length::Fill);

    let detail: Element<'_, Message> = match app.services.get(app.selected) {
        Some(s) => service_detail(app.selected, s),
        None => text("No service selected").into(),
    };

    row![left, detail]
        .spacing(16)
        .height(Length::Fill)
        .into()
}

fn service_detail(index: usize, s: &Service) -> Element<'_, Message> {
    let mut accounts = column![].spacing(10);
    if s.accounts.is_empty() {
        accounts = accounts.push(text("No accounts yet.").color(muted(&Theme::Light)));
    }
    for (a, acc) in s.accounts.iter().enumerate() {
        let status = if acc.signed_in {
            "Signed in"
        } else {
            "Needs sign-in"
        };
        let signed_in = acc.signed_in;
        let card = container(
            row![
                column![
                    text(acc.label.clone()).size(15),
                    text(status).size(12).style(move |t: &Theme| text::Style {
                        color: Some(status_color(t, signed_in)),
                    }),
                ]
                .spacing(2)
                .width(Length::Fill),
                toggler(acc.writes)
                    .label("Allow safe writes")
                    .on_toggle(move |v| Message::ToggleWrites(index, a, v))
                    .text_size(13),
                button(text("Remove").size(13))
                    .padding([6, 12])
                    .on_press(Message::RemoveAccount(index, a))
                    .style(btn_secondary),
            ]
            .spacing(16)
            .align_y(Vertical::Center),
        )
        .padding(14)
        .width(Length::Fill)
        .style(card_style);
        accounts = accounts.push(card);
    }

    let body = column![
        text(s.name).size(26),
        text(s.description).size(14).color(muted(&Theme::Light)),
        text("Accounts").size(16),
        accounts,
        row![
            widget::space().width(Length::Fill),
            button(text("Add account").size(14))
                .padding([8, 16])
                .on_press(Message::OpenAddAccount)
                .style(btn_primary),
        ],
    ]
    .spacing(14);

    container(scrollable(body).height(Length::Fill))
        .padding(22)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(card_style)
        .into()
}

fn filter_button(label: &str, filter: Filter, current: Filter) -> Element<'_, Message> {
    let selected = filter == current;
    button(text(label).size(13))
        .padding([6, 12])
        .on_press(Message::FilterChosen(filter))
        .style(move |t, s| btn_flat(t, s, selected))
        .into()
}

fn activity_view(app: &App) -> Element<'_, Message> {
    let query = app.log_search.to_lowercase();
    let header = row![
        text("Activity").size(24),
        widget::space().width(Length::Fill),
        text_input("Search activity", &app.log_search)
            .on_input(Message::LogSearch)
            .padding(8)
            .width(260)
            .style(input_style),
        filter_button("All", Filter::All, app.filter),
        filter_button("Allowed", Filter::Allowed, app.filter),
        filter_button("Blocked", Filter::Blocked, app.filter),
    ]
    .spacing(8)
    .align_y(Vertical::Center);

    let column_head = row![
        text("Time").size(12).width(60).color(muted(&Theme::Light)),
        text("Agent").size(12).width(100).color(muted(&Theme::Light)),
        text("Service").size(12).width(90).color(muted(&Theme::Light)),
        text("Account").size(12).width(80).color(muted(&Theme::Light)),
        text("Operation").size(12).width(Length::Fill).color(muted(&Theme::Light)),
        text("Decision").size(12).width(90).color(muted(&Theme::Light)),
        text("Reason").size(12).width(230).color(muted(&Theme::Light)),
    ]
    .spacing(10)
    .padding([0, 12]);

    let mut list = column![].spacing(6);
    for r in app.log.iter().filter(|r| match app.filter {
        Filter::All => true,
        Filter::Allowed => r.allowed,
        Filter::Blocked => !r.allowed,
    }) {
        if !query.is_empty()
            && !format!(
                "{} {} {} {} {} {}",
                r.time, r.agent, r.service, r.account, r.operation, r.reason
            )
            .to_lowercase()
            .contains(&query)
        {
            continue;
        }
        let decision = if r.allowed { "Allowed" } else { "Blocked" };
        let allowed = r.allowed;
        let line = row![
            text(r.time.clone()).size(13).width(60),
            text(r.agent).size(13).width(100),
            text(r.service).size(13).width(90),
            text(r.account).size(13).width(80),
            text(r.operation).size(13).width(Length::Fill),
            container(text(decision).size(11))
                .padding([3, 10])
                .width(90)
                .style(move |t| pill_style(t, allowed)),
            text(r.reason).size(12).width(230).color(muted(&Theme::Light)),
        ]
        .spacing(10)
        .align_y(Vertical::Center);
        list = list.push(container(line).padding([8, 12]).width(Length::Fill).style(card_style));
    }

    column![header, column_head, scrollable(list).height(Length::Fill)]
        .spacing(12)
        .height(Length::Fill)
        .into()
}

fn settings_view(app: &App) -> Element<'_, Message> {
    let theme_button = |label: &'static str, choice: ThemeChoice| {
        let selected = app.theme == choice;
        button(text(label).size(14))
            .padding([8, 16])
            .on_press(Message::ThemeChosen(choice))
            .style(move |t, s| btn_flat(t, s, selected))
    };

    let appearance = container(
        column![
            text("Appearance").size(16),
            text("Choose how Nexus accounts looks. Changes apply immediately.")
                .size(13)
                .color(muted(&Theme::Light)),
            row![
                theme_button("System", ThemeChoice::System),
                theme_button("Light", ThemeChoice::Light),
                theme_button("Dark", ThemeChoice::Dark),
            ]
            .spacing(8),
        ]
        .spacing(12),
    )
    .padding(20)
    .width(Length::Fill)
    .style(card_style);

    let data = container(
        column![
            text("Local data").size(16),
            text("Resets the fake services, accounts and activity in this preview.")
                .size(13)
                .color(muted(&Theme::Light)),
            row![button(text("Reset local data").size(14))
                .padding([8, 16])
                .on_press(Message::OpenReset)
                .style(btn_danger)],
        ]
        .spacing(12),
    )
    .padding(20)
    .width(Length::Fill)
    .style(card_style);

    column![text("Settings").size(24), appearance, data]
        .spacing(16)
        .width(Length::Fill)
        .into()
}

fn overlay_card(app: &App) -> Option<Element<'_, Message>> {
    match &app.overlay {
        Overlay::None => None,
        Overlay::AddAccount {
            service,
            label,
            key,
            waiting,
        } => {
            let service_name = app
                .services
                .get(*service)
                .map(|s| s.name)
                .unwrap_or("service");
            let connect: Element<'_, Message> = if *waiting {
                row![
                    text("Waiting for browser…").size(13),
                    button(text("Cancel").size(13))
                        .padding([6, 12])
                        .on_press(Message::CancelConnect)
                        .style(btn_secondary),
                ]
                .spacing(10)
                .align_y(Vertical::Center)
                .into()
            } else {
                button(text("Connect in browser").size(13))
                    .padding([6, 12])
                    .on_press(Message::ConnectBrowser)
                    .style(btn_secondary)
                    .into()
            };
            let can_save = !label.trim().is_empty();
            let card = container(
                column![
                    text(format!("Add account to {service_name}")).size(20),
                    text("Label").size(13).color(muted(&Theme::Light)),
                    text_input("for example work", label)
                        .id("add-label")
                        .on_input(Message::AddLabel)
                        .on_submit(Message::SaveAccount)
                        .padding(10)
                        .style(input_style),
                    text("API key").size(13).color(muted(&Theme::Light)),
                    text_input("paste a key (fake data only)", key)
                        .id("add-key")
                        .secure(true)
                        .on_input(Message::AddKey)
                        .on_submit(Message::SaveAccount)
                        .padding(10)
                        .style(input_style),
                    connect,
                    row![
                        widget::space().width(Length::Fill),
                        button(text("Cancel").size(14))
                            .padding([8, 14])
                            .on_press(Message::CloseOverlay)
                            .style(btn_secondary),
                        button(text("Save").size(14))
                            .padding([8, 18])
                            .on_press_maybe(can_save.then_some(Message::SaveAccount))
                            .style(btn_primary),
                    ]
                    .spacing(8)
                    .align_y(Vertical::Center),
                ]
                .spacing(10),
            )
            .padding(22)
            .width(440)
            .style(card_style);
            Some(card.into())
        }
        Overlay::ConfirmReset => {
            let card = container(
                column![
                    text("Reset local data?").size(20),
                    text(
                        "This puts the fake services, accounts and activity back to the \
                         starting data. Nothing on disk is touched."
                    )
                    .size(14)
                    .color(muted(&Theme::Light)),
                    row![
                        widget::space().width(Length::Fill),
                        button(text("Cancel").size(14))
                            .padding([8, 14])
                            .on_press(Message::CloseOverlay)
                            .style(btn_secondary),
                        button(text("Reset").size(14))
                            .padding([8, 18])
                            .on_press(Message::ConfirmReset)
                            .style(btn_danger),
                    ]
                    .spacing(8)
                    .align_y(Vertical::Center),
                ]
                .spacing(12),
            )
            .padding(22)
            .width(440)
            .style(card_style);
            Some(card.into())
        }
    }
}

fn view(app: &App) -> Element<'_, Message> {
    if BENCH.get().copied().unwrap_or(false) && FIRST_VIEW.set(()).is_ok() {
        let ms = START.get().map(|s| s.elapsed().as_secs_f64() * 1000.0).unwrap_or(0.0);
        println!("first-frame-ms={ms:.1}");
    }

    let page = match app.tab {
        Tab::Services => services_view(app),
        Tab::Activity => activity_view(app),
        Tab::Settings => settings_view(app),
    };
    let main_area = container(page)
        .padding(24)
        .width(Length::Fill)
        .height(Length::Fill);
    let base = row![sidebar(app), main_area]
        .height(Length::Fill)
        .width(Length::Fill);

    let base = container(base)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(page_style);

    match overlay_card(app) {
        None => base.into(),
        Some(card) => {
            // Opaque stops events reaching the base; the mouse_area closes on backdrop click.
            let layer = opaque(
                mouse_area(
                    center(opaque(card))
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .style(scrim_style),
                )
                .on_press(Message::CloseOverlay),
            );
            stack(vec![base.into(), layer.into()]).into()
        }
    }
}

// ---------------------------------------------------------------------------
// Entry point and --bench
// ---------------------------------------------------------------------------

fn read_rss_mb() -> f64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS:"))
                .and_then(|l| l.split_whitespace().nth(1).map(str::to_owned))
                .and_then(|kb| kb.parse::<f64>().ok())
        })
        .map(|kb| kb / 1024.0)
        .unwrap_or(-1.0)
}

fn main() -> iced::Result {
    START.get_or_init(Instant::now);
    let bench = std::env::args().any(|a| a == "--bench");
    let _ = BENCH.set(bench);

    if bench {
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(3));
            println!("rss-mb={:.1}", read_rss_mb());
            let renderer = std::env::var("ICED_BACKEND").unwrap_or_else(|_| "default".to_string());
            println!("renderer={renderer}");
            std::process::exit(0);
        });
    }

    iced::application(boot, update, view)
        .title("Nexus accounts")
        .theme(theme_of)
        .subscription(|_| event::listen_with(on_event))
        .default_font(Font::DEFAULT)
        .window_size(Size::new(1100.0, 700.0))
        .centered()
        .run()
}
