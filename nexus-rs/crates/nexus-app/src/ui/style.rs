//! Colours and widget styles, in the look of HeroUI (heroui.com, default theme): near-black
//! or near-white page, cards with a hairline border instead of a shadow, pill buttons and
//! chips, one blue accent and everything else neutral.
//!
//! Every colour comes from [`Colors`], picked by whether the active theme is dark, so text
//! is never drawn with a colour made for the other theme. A test checks the contrast of every
//! text/background pair where it is drawn (WCAG AA, 4.5:1) and of every dot and mark (3:1).
//!
//! Where a HeroUI value fails that test, the hue is kept and only the lightness moves, as
//! little as the test needs. Each such value says so in a comment, with the ratio it had.

use iced::overlay::menu;
use iced::widget::{button, checkbox, container, pick_list, scrollable, text, text_input, toggler};
use iced::{Background, Border, Color, Font, Theme, border};

/// Inter, the font HeroUI uses (bundled; see `docs/third-party.md`). The medium weight is a
/// file of its own whose family is called "Inter Medium", so it is asked for by that name,
/// and with the weight the file has: iced's text engine only uses a face whose weight is
/// exactly the weight asked for (asking for the family alone falls back to a system font).
pub const REGULAR: Font = Font::with_name("Inter");
pub const MEDIUM: Font = Font {
    weight: iced::font::Weight::Medium,
    ..Font::with_name("Inter Medium")
};

#[derive(Clone, Copy)]
pub struct Colors {
    /// The page behind everything.
    pub bg: Color,
    pub sidebar: Color,
    /// Cards.
    pub surface: Color,
    /// A raised surface: the active nav row, a box inside a card, a text field.
    pub surface_alt: Color,
    /// A third level: the track of a segmented control.
    pub tertiary: Color,
    /// The fill of secondary buttons and neutral chips.
    pub default_fill: Color,
    /// The active tab of a segmented control.
    pub segment: Color,
    pub border: Color,
    /// The hairline between the sidebar and the page.
    pub separator: Color,
    pub text: Color,
    pub muted: Color,
    /// The fill of the primary button, the switch and the focus ring.
    pub primary: Color,
    pub on_primary: Color,
    /// The accent as text (links, the accent chip). Lighter than `primary` in the dark
    /// theme and darker in the light one, so it reads on the surfaces.
    pub primary_text: Color,
    /// Tints are the colour at 15% over whatever is behind (so they carry an alpha).
    pub primary_soft: Color,
    pub good: Color,
    pub good_soft: Color,
    pub bad: Color,
    pub bad_soft: Color,
    /// The fill of a red button that has white text.
    pub bad_solid: Color,
    pub warn: Color,
    pub warn_soft: Color,
    /// The colours of the status dots. A dot is a shape, not text, so it only has to reach
    /// 3:1 against its surface; that lets it be the bright green people expect, where the
    /// text greens above have to be dark enough to read.
    pub signal_good: Color,
    pub signal_bad: Color,
    pub signal_warn: Color,
}

const fn rgb(hex: u32) -> Color {
    Color::from_rgb8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// A colour at 15% over whatever it is drawn on.
const fn tint(hex: u32) -> Color {
    Color::from_rgba8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8, 0.15)
}

// Deviations from HeroUI's own values (hue kept, lightness only; ratios are the worst case
// over the surfaces the colour is drawn on):
//   primary         #0585f6 -> #0475d8   white text on it: 3.60 -> 4.53
//   primary_text    #0585f6 -> #0462b5   on the light surfaces: 3.07 -> 4.51
//   muted           #70717b -> #686972   on the light track: 4.03 -> 4.53
//   good, warn, bad (light) #17c964 -> #0d743a, #f5a425 -> #905b07, #fe393c -> #c30104:
//                   1.7 to 3.0 -> 4.5 or more (text on its own tint)
//   bad_solid       (light) #fe393c -> #eb0105   white text on it: 3.50 -> 4.53
//   signal_good, signal_warn (light) #17c964 -> #119b4d, #f5a425 -> #bd7608: 1.8 -> 3.14
pub const LIGHT: Colors = Colors {
    bg: rgb(0xF4F5F4),
    sidebar: rgb(0xFFFEFE),
    surface: rgb(0xFFFEFE),
    surface_alt: rgb(0xEFEFF0),
    tertiary: rgb(0xEAEAEB),
    default_fill: rgb(0xEBEBEC),
    segment: rgb(0xFFFEFE),
    border: rgb(0xDCDEE1),
    separator: rgb(0xE5E4E6),
    text: rgb(0x19181A),
    muted: rgb(0x686972),
    primary: rgb(0x0475D8),
    on_primary: rgb(0xFDFCFD),
    primary_text: rgb(0x0462B5),
    primary_soft: tint(0x0585F6),
    good: rgb(0x0D743A),
    good_soft: tint(0x17C964),
    bad: rgb(0xC30104),
    bad_soft: tint(0xFE393C),
    bad_solid: rgb(0xEB0105),
    warn: rgb(0x905B07),
    warn_soft: tint(0xF5A425),
    signal_good: rgb(0x119B4D),
    signal_bad: rgb(0xFE393C),
    signal_warn: rgb(0xBD7608),
};

// Dark deviations:
//   primary         #0585f6 -> #0475d8   white text on it: 3.60 -> 4.53
//   primary_text    #0585f6 -> #2e9bfb   on the raised surfaces: 4.04 -> 4.51
//   bad             #db3a3f -> #e57074   on its own tint over the raised surface: 3.08 -> 4.52
//   bad_solid       #db3a3f -> #da353a   white text on it: 4.38 -> 4.52
pub const DARK: Colors = Colors {
    bg: rgb(0x070606),
    sidebar: rgb(0x19181A),
    surface: rgb(0x19181A),
    surface_alt: rgb(0x232325),
    tertiary: rgb(0x272628),
    default_fill: rgb(0x27272A),
    segment: rgb(0x46464C),
    border: rgb(0x29292C),
    separator: rgb(0x202024),
    text: rgb(0xFDFCFD),
    muted: rgb(0x9F9FA9),
    primary: rgb(0x0475D8),
    on_primary: rgb(0xFDFCFD),
    primary_text: rgb(0x2E9BFB),
    primary_soft: tint(0x0585F6),
    good: rgb(0x17C964),
    good_soft: tint(0x17C964),
    bad: rgb(0xE57074),
    bad_soft: tint(0xDB3A3F),
    bad_solid: rgb(0xDA353A),
    warn: rgb(0xF6B751),
    warn_soft: tint(0xF6B751),
    signal_good: rgb(0x17C964),
    signal_bad: rgb(0xDB3A3F),
    signal_warn: rgb(0xF6B751),
};

pub fn colors(theme: &Theme) -> Colors {
    if theme.extended_palette().is_dark {
        DARK
    } else {
        LIGHT
    }
}

/// The theme for a colour set: iced's own widgets (scrollbar) take their accents from it.
pub fn theme_for(dark: bool) -> Theme {
    let c = if dark { DARK } else { LIGHT };
    Theme::custom(
        if dark { "Nexus Dark" } else { "Nexus Light" }.to_string(),
        iced::theme::Palette {
            background: c.bg,
            text: c.text,
            primary: c.primary,
            success: c.good,
            warning: c.warn,
            danger: c.bad,
        },
    )
}

/// `front` (with its alpha) drawn over `back`: what a tint looks like on a surface.
pub fn tint_over(front: Color, back: Color) -> Color {
    Color {
        r: front.r * front.a + back.r * (1.0 - front.a),
        g: front.g * front.a + back.g * (1.0 - front.a),
        b: front.b * front.a + back.b * (1.0 - front.a),
        a: 1.0,
    }
}

// ---- containers ----------------------------------------------------------------------

pub fn page(t: &Theme) -> container::Style {
    let c = colors(t);
    container::Style {
        text_color: Some(c.text),
        background: Some(Background::Color(c.bg)),
        ..Default::default()
    }
}

pub fn sidebar(t: &Theme) -> container::Style {
    let c = colors(t);
    container::Style {
        text_color: Some(c.text),
        background: Some(Background::Color(c.sidebar)),
        ..Default::default()
    }
}

/// The one-pixel line along the sidebar's edge.
pub fn separator(t: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(colors(t).separator)),
        ..Default::default()
    }
}

/// Cards: a hairline border is the elevation (no shadow: the software renderer draws none).
pub fn card(t: &Theme) -> container::Style {
    let c = colors(t);
    container::Style {
        text_color: Some(c.text),
        background: Some(Background::Color(c.surface)),
        border: border::rounded(16).width(1).color(c.border),
        ..Default::default()
    }
}

/// A dialog: a card with rounder corners.
pub fn dialog(t: &Theme) -> container::Style {
    let c = colors(t);
    container::Style {
        text_color: Some(c.text),
        background: Some(Background::Color(c.surface)),
        border: border::rounded(20).width(1).color(c.border),
        ..Default::default()
    }
}

/// A quieter box inside a card (the code block, an account, the selected log line's detail).
pub fn inset(t: &Theme) -> container::Style {
    let c = colors(t);
    container::Style {
        text_color: Some(c.text),
        background: Some(Background::Color(c.surface_alt)),
        border: border::rounded(12).width(1).color(c.separator),
        ..Default::default()
    }
}

/// The track a segmented control's buttons sit in.
pub fn segment_track(t: &Theme) -> container::Style {
    let c = colors(t);
    container::Style {
        background: Some(Background::Color(c.tertiary)),
        border: border::rounded(999),
        ..Default::default()
    }
}

pub fn scrim(_t: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.5))),
        ..Default::default()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Good,
    Bad,
    Warn,
    Neutral,
    Accent,
}

/// The background and text colour of a tone. The background of a coloured tone is a tint
/// (it has an alpha); the neutral one is the plain default fill.
pub fn tone_colors(c: &Colors, tone: Tone) -> (Color, Color) {
    match tone {
        Tone::Good => (c.good_soft, c.good),
        Tone::Bad => (c.bad_soft, c.bad),
        Tone::Warn => (c.warn_soft, c.warn),
        Tone::Neutral => (c.default_fill, c.muted),
        Tone::Accent => (c.primary_soft, c.primary_text),
    }
}

/// A soft status chip: "Allowed", "Blocked", "Not found".
pub fn pill(tone: Tone) -> impl Fn(&Theme) -> container::Style {
    move |t| {
        let c = colors(t);
        let (bg, fg) = tone_colors(&c, tone);
        container::Style {
            text_color: Some(fg),
            background: Some(Background::Color(bg)),
            border: border::rounded(999),
            ..Default::default()
        }
    }
}

/// The notice bar. It floats over the page, so its background is solid (the tint worked
/// out over a card), never see-through.
pub fn banner(tone: Tone) -> impl Fn(&Theme) -> container::Style {
    move |t| {
        let c = colors(t);
        let (bg, fg) = tone_colors(&c, tone);
        container::Style {
            text_color: Some(fg),
            background: Some(Background::Color(tint_over(bg, c.surface))),
            border: Border {
                color: Color { a: 0.4, ..fg },
                width: 1.0,
                radius: 12.0.into(),
            },
            ..Default::default()
        }
    }
}

/// A coloured dot (server status). Drawn, not a glyph, so it never depends on a font.
pub fn dot(tone: Tone) -> impl Fn(&Theme) -> container::Style {
    move |t| {
        let c = colors(t);
        let colour = match tone {
            Tone::Good => c.signal_good,
            Tone::Bad => c.signal_bad,
            Tone::Warn => c.signal_warn,
            Tone::Neutral | Tone::Accent => c.muted,
        };
        container::Style {
            background: Some(Background::Color(colour)),
            border: border::rounded(999),
            ..Default::default()
        }
    }
}

// ---- text ----------------------------------------------------------------------------

pub fn muted(t: &Theme) -> text::Style {
    text::Style {
        color: Some(colors(t).muted),
    }
}

pub fn toned(tone: Tone) -> impl Fn(&Theme) -> text::Style {
    move |t| {
        let c = colors(t);
        text::Style {
            color: Some(match tone {
                Tone::Good => c.good,
                Tone::Bad => c.bad,
                Tone::Warn => c.warn,
                Tone::Neutral => c.muted,
                Tone::Accent => c.primary_text,
            }),
        }
    }
}

// ---- buttons -------------------------------------------------------------------------

fn base_button(bg: Color, fg: Color, border: Border) -> button::Style {
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: fg,
        border,
        ..Default::default()
    }
}

/// Every button is a pill; rows and tabs use their own radius.
const PILL: f32 = 999.0;

pub fn primary(t: &Theme, status: button::Status) -> button::Style {
    let c = colors(t);
    match status {
        button::Status::Active => base_button(c.primary, c.on_primary, border::rounded(PILL)),
        // Hovering darkens (never lightens), so the white text keeps its contrast.
        button::Status::Hovered => base_button(
            mix(c.primary, Color::BLACK, 0.12),
            c.on_primary,
            border::rounded(PILL),
        ),
        button::Status::Pressed => base_button(
            mix(c.primary, Color::BLACK, 0.22),
            c.on_primary,
            border::rounded(PILL),
        ),
        // Clearly inert: the neutral fill and muted text. Never the filled blue.
        button::Status::Disabled => base_button(c.default_fill, c.muted, border::rounded(PILL)),
    }
}

pub fn secondary(t: &Theme, status: button::Status) -> button::Style {
    let c = colors(t);
    let edge = border::rounded(PILL);
    match status {
        button::Status::Active => base_button(c.default_fill, c.text, edge),
        button::Status::Hovered => base_button(mix(c.default_fill, c.text, 0.08), c.text, edge),
        button::Status::Pressed => base_button(mix(c.default_fill, c.text, 0.14), c.text, edge),
        button::Status::Disabled => base_button(c.default_fill, c.muted, edge),
    }
}

/// A red button: the soft tint with red text, like the danger chip.
pub fn danger(t: &Theme, status: button::Status) -> button::Style {
    let c = colors(t);
    let edge = border::rounded(PILL);
    match status {
        button::Status::Active => base_button(c.bad_soft, c.bad, edge),
        button::Status::Hovered | button::Status::Pressed => base_button(
            Color {
                a: 0.28,
                ..c.bad_soft
            },
            c.bad,
            edge,
        ),
        button::Status::Disabled => base_button(c.default_fill, c.muted, edge),
    }
}

/// The filled red button of a confirm dialog.
pub fn danger_solid(t: &Theme, status: button::Status) -> button::Style {
    let c = colors(t);
    let edge = border::rounded(PILL);
    match status {
        button::Status::Active => base_button(c.bad_solid, c.on_primary, edge),
        button::Status::Hovered | button::Status::Pressed => {
            base_button(mix(c.bad_solid, Color::BLACK, 0.14), c.on_primary, edge)
        }
        button::Status::Disabled => base_button(c.default_fill, c.muted, edge),
    }
}

/// A chip that can be pressed (the "N projects use their own nexus entry" disclosure): the
/// soft tint of its tone, a little stronger under the pointer.
pub fn chip_button(tone: Tone) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |t, status| {
        let c = colors(t);
        let (bg, fg) = tone_colors(&c, tone);
        let bg = match status {
            button::Status::Hovered | button::Status::Pressed => Color { a: 0.28, ..bg },
            _ => bg,
        };
        base_button(bg, fg, border::rounded(PILL))
    }
}

/// Nav items and list rows: transparent until hovered, on the raised surface when selected.
pub fn flat(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |t, status| {
        let c = colors(t);
        let (bg, fg) = match (selected, status) {
            (true, _) => (c.surface_alt, c.text),
            (false, button::Status::Hovered | button::Status::Pressed) => {
                (mix(c.surface, c.surface_alt, 0.6), c.text)
            }
            (false, _) => (Color::TRANSPARENT, c.text),
        };
        base_button(bg, fg, border::rounded(12))
    }
}

/// Which of the segmented buttons is on: the active one is a raised pill on the track.
pub fn segment(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |t, status| {
        let c = colors(t);
        let (bg, fg) = match (selected, status) {
            (true, _) => (c.segment, c.text),
            (false, button::Status::Hovered | button::Status::Pressed) => {
                (Color::TRANSPARENT, c.text)
            }
            (false, _) => (Color::TRANSPARENT, c.muted),
        };
        base_button(bg, fg, border::rounded(PILL))
    }
}

// ---- inputs --------------------------------------------------------------------------

pub fn input(t: &Theme, status: text_input::Status) -> text_input::Style {
    let c = colors(t);
    let focused = matches!(status, text_input::Status::Focused { .. });
    let disabled = matches!(status, text_input::Status::Disabled);
    text_input::Style {
        background: Background::Color(if disabled { c.tertiary } else { c.surface_alt }),
        border: border::rounded(12)
            .width(if focused { 2 } else { 1 })
            .color(if focused { c.primary } else { c.border }),
        icon: c.muted,
        placeholder: c.muted,
        value: c.text,
        // A tint of the accent: the selected text stays readable over it.
        selection: Color {
            a: 0.35,
            ..c.primary
        },
    }
}

/// The switch: a pill track with a round knob; blue when on.
pub fn switch(t: &Theme, status: toggler::Status) -> toggler::Style {
    let c = colors(t);
    let (on, hovered, disabled) = match status {
        toggler::Status::Active { is_toggled } => (is_toggled, false, false),
        toggler::Status::Hovered { is_toggled } => (is_toggled, true, false),
        toggler::Status::Disabled { is_toggled } => (is_toggled, false, true),
    };
    let off_track = mix(c.surface_alt, c.muted, 0.55);
    let track = match (on, disabled) {
        (true, false) => {
            if hovered {
                mix(c.primary, Color::BLACK, 0.12)
            } else {
                c.primary
            }
        }
        (true, true) => mix(c.primary, c.surface_alt, 0.5),
        (false, _) => off_track,
    };
    toggler::Style {
        background: Background::Color(track),
        background_border_width: 0.0,
        background_border_color: Color::TRANSPARENT,
        foreground: Background::Color(c.on_primary),
        foreground_border_width: 0.0,
        foreground_border_color: Color::TRANSPARENT,
        text_color: Some(c.text),
        border_radius: None,
        padding_ratio: 0.12,
    }
}

/// A thin neutral scrollbar: no rail, a muted rounded thumb that darkens under the pointer.
pub fn scroll(t: &Theme, status: scrollable::Status) -> scrollable::Style {
    let c = colors(t);
    let strong = matches!(
        status,
        scrollable::Status::Hovered {
            is_vertical_scrollbar_hovered: true,
            ..
        } | scrollable::Status::Dragged {
            is_vertical_scrollbar_dragged: true,
            ..
        }
    );
    let thumb = Color {
        a: if strong { 0.8 } else { 0.4 },
        ..c.muted
    };
    let rail = scrollable::Rail {
        background: None,
        border: border::rounded(999),
        scroller: scrollable::Scroller {
            background: Background::Color(thumb),
            border: border::rounded(999),
        },
    };
    scrollable::Style {
        vertical_rail: rail,
        horizontal_rail: rail,
        ..scrollable::default(t, status)
    }
}

/// A check box: a rounded square, blue with a white tick when on.
pub fn check(t: &Theme, status: checkbox::Status) -> checkbox::Style {
    let c = colors(t);
    let (on, hovered) = match status {
        checkbox::Status::Active { is_checked } => (is_checked, false),
        checkbox::Status::Hovered { is_checked } => (is_checked, true),
        checkbox::Status::Disabled { is_checked } => (is_checked, false),
    };
    let edge = mix(c.surface_alt, c.muted, 0.55);
    checkbox::Style {
        background: Background::Color(if on {
            if hovered {
                mix(c.primary, Color::BLACK, 0.12)
            } else {
                c.primary
            }
        } else {
            c.surface_alt
        }),
        icon_color: c.on_primary,
        border: border::rounded(6).width(if on { 0 } else { 1 }).color(edge),
        text_color: Some(c.text),
    }
}

/// The closed drop-down: the same box as a text field.
pub fn pick(t: &Theme, status: pick_list::Status) -> pick_list::Style {
    let c = colors(t);
    let open = matches!(status, pick_list::Status::Opened { .. });
    pick_list::Style {
        text_color: c.text,
        placeholder_color: c.muted,
        handle_color: c.muted,
        background: Background::Color(c.surface_alt),
        border: border::rounded(12)
            .width(if open { 2 } else { 1 })
            .color(if open { c.primary } else { c.border }),
    }
}

/// The open list of a drop-down.
pub fn pick_menu(t: &Theme) -> menu::Style {
    let c = colors(t);
    menu::Style {
        background: Background::Color(c.surface),
        border: border::rounded(12).width(1).color(c.border),
        text_color: c.text,
        selected_text_color: c.text,
        selected_background: Background::Color(c.surface_alt),
        shadow: iced::Shadow::default(),
    }
}

/// `a` moved `amount` of the way towards `b`.
fn mix(a: Color, b: Color, amount: f32) -> Color {
    Color {
        r: a.r + (b.r - a.r) * amount,
        g: a.g + (b.g - a.g) * amount,
        b: a.b + (b.b - a.b) * amount,
        a: 1.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(c: Color) -> f32 {
        let lin = |v: f32| {
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
    }

    /// WCAG contrast ratio, 1 to 21.
    fn contrast(a: Color, b: Color) -> f32 {
        let (la, lb) = (luminance(a), luminance(b));
        let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// Every text colour on every surface it is drawn on must reach WCAG AA (4.5:1) in both
    /// themes. All the failures are collected, so one run shows the whole list.
    #[test]
    fn text_is_readable_in_both_themes() {
        let mut failures: Vec<String> = vec![];
        let mut check = |name: &str, what: &str, fg: Color, bg: Color| {
            let ratio = contrast(fg, bg);
            if ratio < 4.5 {
                failures.push(format!("{name} {what}: contrast {ratio:.2} is below 4.5"));
            }
        };
        for (name, c) in [("light", LIGHT), ("dark", DARK)] {
            // Plain text and muted text: on the page, cards, raised surfaces, the track and
            // the neutral fill (the neutral chips and the secondary buttons).
            let all = [
                ("page", c.bg),
                ("sidebar", c.sidebar),
                ("card", c.surface),
                ("raised", c.surface_alt),
                ("track", c.tertiary),
                ("fill", c.default_fill),
            ];
            for (surface, bg) in all {
                check(name, &format!("text on {surface}"), c.text, bg);
                check(name, &format!("muted on {surface}"), c.muted, bg);
                check(
                    name,
                    &format!("accent text on {surface}"),
                    c.primary_text,
                    bg,
                );
            }
            // The active tab of a segmented control carries plain text only.
            check(name, "text on the active tab", c.text, c.segment);
            // Coloured text on the surfaces a chip or line can sit on, and on its own tint.
            let places = [
                ("page", c.bg),
                ("card", c.surface),
                ("raised", c.surface_alt),
            ];
            for (tone, label) in [
                (Tone::Good, "good"),
                (Tone::Bad, "bad"),
                (Tone::Warn, "warn"),
                (Tone::Accent, "accent"),
            ] {
                let (bg, fg) = tone_colors(&c, tone);
                for (surface, base) in places {
                    check(name, &format!("{label} on {surface}"), fg, base);
                    check(
                        name,
                        &format!("{label} chip on {surface}"),
                        fg,
                        tint_over(bg, base),
                    );
                }
            }
            // The neutral chip is the default fill with muted text (checked above); the
            // buttons: white on the blue and on the solid red.
            check(name, "on_primary on primary", c.on_primary, c.primary);
            check(name, "on_primary on bad_solid", c.on_primary, c.bad_solid);
            // The notice bar is a solid tint over a card.
            for tone in [Tone::Good, Tone::Bad, Tone::Warn, Tone::Accent] {
                let (bg, fg) = tone_colors(&c, tone);
                check(name, "notice text", fg, tint_over(bg, c.surface));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// The status dots and the blue (the switch, the focus ring) are shapes: 3:1 against
    /// every surface they sit on, and the dots must not be the same colour as the text
    /// greens (the light one read as near-black).
    #[test]
    fn the_status_dots_stand_out_from_every_surface() {
        let mut failures: Vec<String> = vec![];
        for (name, c) in [("light", LIGHT), ("dark", DARK)] {
            for (surface, bg) in [
                ("page", c.bg),
                ("sidebar", c.sidebar),
                ("card", c.surface),
                ("raised", c.surface_alt),
            ] {
                for (what, mark) in [
                    ("good dot", c.signal_good),
                    ("bad dot", c.signal_bad),
                    ("warn dot", c.signal_warn),
                    ("blue", c.primary),
                ] {
                    let ratio = contrast(mark, bg);
                    if ratio < 3.0 {
                        failures.push(format!(
                            "{name} {what} on {surface}: contrast {ratio:.2} is below 3"
                        ));
                    }
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        // In the light theme the dot is a clearer green than the text green, which is
        // dark enough to read but looks black at dot size.
        let bright = |c: Color| c.g - c.r.max(c.b);
        assert!(bright(LIGHT.signal_good) > bright(LIGHT.good));
    }

    #[test]
    fn the_tints_are_fifteen_percent() {
        for c in [LIGHT, DARK] {
            for tint in [c.primary_soft, c.good_soft, c.bad_soft, c.warn_soft] {
                assert!((tint.a - 0.15).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn the_theme_is_picked_by_whether_it_is_dark() {
        assert!(!theme_for(false).extended_palette().is_dark);
        assert!(theme_for(true).extended_palette().is_dark);
        assert_eq!(colors(&theme_for(true)).bg, DARK.bg);
        assert_eq!(colors(&theme_for(false)).bg, LIGHT.bg);
    }
}
