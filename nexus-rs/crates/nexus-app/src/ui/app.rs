//! The iced application: owns the [`Model`], runs [`Effect`]s as tasks and turns window
//! events into messages.

use std::sync::Arc;
use std::time::Duration;

use iced::keyboard::{self, key};
use iced::widget::operation;
use iced::{Element, Size, Subscription, Task, Theme, event, system, window};

use crate::backend::{Backend, run_effect};
use crate::cli::PanelOptions;
use crate::model::{Dialog, Effect, Model, Msg, Screen, update as model_update};
use crate::prefs::ThemePref;
use crate::ui::{style, view};

#[derive(Debug, Clone)]
pub enum Message {
    Model(Msg),
    /// The result of an effect.
    Done(Option<Msg>),
    FocusNext,
    FocusPrev,
    SystemTheme(iced::theme::Mode),
    #[cfg(feature = "demo")]
    Tour(crate::ui::tour::TourMsg),
}

pub struct App {
    pub(crate) model: Model,
    backend: Arc<dyn Backend>,
    system_dark: bool,
    /// Extra drawing scale on top of the display's own (1.0 unless `--scale` is given).
    scale: f32,
    #[cfg(feature = "demo")]
    pub(crate) tour: Option<crate::ui::tour::Tour>,
}

impl App {
    fn new(backend: Arc<dyn Backend>, options: &PanelOptions) -> (App, Task<Message>) {
        let model = Model::new(
            backend.config_dir().display().to_string(),
            backend.services(),
            backend.load_prefs(),
        );
        let mut app = App {
            model,
            backend,
            system_dark: false,
            scale: options.scale_percent.map_or(1.0, |p| p as f32 / 100.0),
            #[cfg(feature = "demo")]
            tour: options.tour.clone().map(crate::ui::tour::Tour::new),
        };
        let mut tasks = vec![system::theme().map(Message::SystemTheme)];
        tasks.push(app.run_effects(Model::startup_effects()));
        #[cfg(feature = "demo")]
        if app.tour.is_some() {
            tasks.push(crate::ui::tour::start());
        }
        (app, Task::batch(tasks))
    }

    pub(crate) fn run_effects(&mut self, effects: Vec<Effect>) -> Task<Message> {
        Task::batch(effects.into_iter().map(|effect| match effect {
            Effect::Copy(text) => iced::clipboard::write(text.expose().to_string()),
            other => {
                let backend = self.backend.clone();
                Task::perform(run_effect(backend, other), Message::Done)
            }
        }))
    }

    /// Apply a model message and run what it asks for.
    pub(crate) fn apply(&mut self, msg: Msg) -> Task<Message> {
        let was_open = self.model.dialog.is_some();
        let now = self.backend.now_secs();
        let effects = model_update(&mut self.model, msg, now);
        let mut tasks = vec![self.run_effects(effects)];
        // A fresh "name this account" form gets the keyboard.
        if !was_open && matches!(&self.model.dialog, Some(Dialog::Add(add)) if !add.existing) {
            tasks.push(operation::focus(view::ADD_LABEL_ID));
        }
        if !was_open && matches!(&self.model.dialog, Some(Dialog::AddService(_))) {
            tasks.push(operation::focus(view::SERVICE_NAME_ID));
        }
        Task::batch(tasks)
    }

    fn dark(&self) -> bool {
        match self.model.prefs.theme {
            ThemePref::Light => false,
            ThemePref::Dark => true,
            ThemePref::System => self.system_dark,
        }
    }
}

fn update(app: &mut App, message: Message) -> Task<Message> {
    match message {
        Message::Model(msg) => app.apply(msg),
        Message::Done(Some(msg)) => app.apply(msg),
        Message::Done(None) => Task::none(),
        Message::FocusNext => operation::focus_next(),
        Message::FocusPrev => operation::focus_previous(),
        Message::SystemTheme(mode) => {
            app.system_dark = mode == iced::theme::Mode::Dark;
            Task::none()
        }
        #[cfg(feature = "demo")]
        Message::Tour(msg) => crate::ui::tour::update(app, msg),
    }
}

fn view(app: &App) -> Element<'_, Message> {
    view::app(&app.model, app.backend.now_secs()).map(Message::Model)
}

fn theme(app: &App) -> Option<Theme> {
    Some(style::theme_for(app.dark()))
}

fn subscription(app: &App) -> Subscription<Message> {
    let mut subs = vec![
        event::listen_with(on_event),
        system::theme_changes().map(Message::SystemTheme),
    ];
    if app.model.is_waiting() {
        subs.push(iced::time::every(Duration::from_secs(1)).map(|_| Message::Model(Msg::Tick)));
    }
    if matches!(app.model.screen, Screen::Agents | Screen::FirstRun) {
        subs.push(
            iced::time::every(Duration::from_secs(4)).map(|_| Message::Model(Msg::PollServer)),
        );
    }
    Subscription::batch(subs)
}

fn on_event(event: event::Event, _status: event::Status, _window: window::Id) -> Option<Message> {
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
        }) => Some(Message::Model(Msg::Escape)),
        _ => None,
    }
}

/// The name the window gives the desktop: the basename of `packaging/linux/nexus-guard.desktop`.
/// On Wayland the launcher's icon is found by matching it, so the two must stay the same.
/// Only Linux uses it (macOS and Windows take the icon from the bundle and the .exe); the
/// test build keeps it everywhere so the launcher entry is checked on every system.
#[cfg(any(target_os = "linux", test))]
pub const APPLICATION_ID: &str = "nexus-guard";

/// The window icon: 64 by 64 raw RGBA, so no image decoder goes into the program. See
/// `assets/README.md` for how it is made.
const WINDOW_ICON: &[u8] = include_bytes!("../../assets/window-icon-64.rgba");
const WINDOW_ICON_SIDE: u32 = 64;

/// Inter, Latin subset, regular and medium (SIL OFL 1.1; where they came from and how they
/// were unpacked is in `docs/third-party.md`). Characters outside the subset fall back to
/// a system font.
const INTER_REGULAR: &[u8] = include_bytes!("../../assets/fonts/Inter-Regular-latin.ttf");
const INTER_MEDIUM: &[u8] = include_bytes!("../../assets/fonts/Inter-Medium-latin.ttf");

fn window_icon() -> Option<window::Icon> {
    window::icon::from_rgba(WINDOW_ICON.to_vec(), WINDOW_ICON_SIDE, WINDOW_ICON_SIDE).ok()
}

/// How the panel's window opens.
pub(crate) fn window_settings() -> window::Settings {
    window::Settings {
        size: Size::new(1100.0, 720.0),
        min_size: Some(Size::new(860.0, 560.0)),
        icon: window_icon(),
        #[cfg(target_os = "linux")]
        platform_specific: window::settings::PlatformSpecific {
            application_id: APPLICATION_ID.to_string(),
            ..Default::default()
        },
        ..Default::default()
    }
}

pub fn run(backend: Arc<dyn Backend>, options: PanelOptions) -> iced::Result {
    iced::application(move || App::new(backend.clone(), &options), update, view)
        .title("Nexus")
        .font(INTER_REGULAR)
        .font(INTER_MEDIUM)
        .default_font(style::REGULAR)
        .theme(theme)
        .scale_factor(|app: &App| app.scale)
        .subscription(subscription)
        .window(window_settings())
        .centered()
        .run()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two font files are TrueType, and the family names are the ones `style::REGULAR`
    /// and `style::MEDIUM` ask for (the medium file's family really is "Inter Medium").
    /// `usWeightClass` of the OS/2 table, as two bytes.
    fn os2_weight(font: &[u8]) -> u16 {
        let tables = u16::from_be_bytes([font[4], font[5]]) as usize;
        for i in 0..tables {
            let at = 12 + i * 16;
            if &font[at..at + 4] == b"OS/2" {
                let offset = u32::from_be_bytes(font[at + 8..at + 12].try_into().unwrap()) as usize;
                return u16::from_be_bytes([font[offset + 4], font[offset + 5]]);
            }
        }
        0
    }

    #[test]
    fn the_bundled_fonts_have_the_names_the_style_asks_for() {
        let has = |font: &[u8], name: &str| {
            let utf16: Vec<u8> = name.encode_utf16().flat_map(u16::to_be_bytes).collect();
            font.windows(utf16.len()).any(|w| w == utf16.as_slice())
        };
        for font in [INTER_REGULAR, INTER_MEDIUM] {
            assert_eq!(&font[..4], &[0, 1, 0, 0], "a TrueType file");
        }
        assert!(has(INTER_REGULAR, "Inter Regular"));
        assert!(has(INTER_MEDIUM, "Inter Medium"));
        assert_eq!(
            format!("{:?}", style::REGULAR),
            format!("{:?}", iced::Font::with_name("Inter"))
        );
        // The medium file is weight 500 (OS/2 usWeightClass), and a face is only used for
        // exactly the weight asked for.
        assert_eq!(style::MEDIUM.weight, iced::font::Weight::Medium);
        assert_eq!(
            style::MEDIUM.family,
            iced::font::Family::Name("Inter Medium")
        );
        assert_eq!(os2_weight(INTER_REGULAR), 400);
        assert_eq!(os2_weight(INTER_MEDIUM), 500);
    }

    #[test]
    fn the_window_has_an_icon_of_the_size_it_says() {
        assert_eq!(
            WINDOW_ICON.len(),
            (WINDOW_ICON_SIDE * WINDOW_ICON_SIDE * 4) as usize
        );
        assert!(window_settings().icon.is_some());
        // Not blank: some pixel is visible.
        assert!(WINDOW_ICON.chunks(4).any(|px| px[3] > 0));
    }

    /// The launcher entry and the window name each other: a Wayland desktop finds the icon
    /// only if the application id is the entry's file name, and an X11 one by its class.
    #[test]
    fn the_launcher_entry_matches_the_application_id() {
        let entry = include_str!("../../../../packaging/linux/nexus-guard.desktop");
        let line = |key: &str| {
            entry
                .lines()
                .find_map(|l| l.strip_prefix(key))
                .map(str::trim)
                .unwrap_or_default()
                .to_string()
        };
        assert_eq!(line("StartupWMClass="), APPLICATION_ID);
        assert_eq!(line("Icon="), APPLICATION_ID);
        #[cfg(target_os = "linux")]
        assert_eq!(
            window_settings().platform_specific.application_id,
            APPLICATION_ID
        );
    }
}
