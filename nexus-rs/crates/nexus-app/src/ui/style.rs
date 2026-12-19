//! Colours and widget styles. Every colour comes from [`Colors`], picked by whether the
//! active theme is dark, so text is never drawn with a colour made for the other theme (the
//! spike read the muted colour from the light theme whatever was active, which left it too
//! dim in dark mode). A test checks the contrast of every text/background pair.

use iced::widget::{button, container, text, text_input};
use iced::{Background, Border, Color, Theme, border};

#[derive(Clone, Copy)]
pub struct Colors {
    pub bg: Color,
    pub sidebar: Color,
    pub surface: Color,
    pub surface_alt: Color,
    pub border: Color,
    pub text: Color,
    pub muted: Color,
    pub primary: Color,
    pub on_primary: Color,
    pub primary_soft: Color,
    pub on_primary_soft: Color,
    pub good: Color,
    pub good_soft: Color,
    pub bad: Color,
    pub bad_soft: Color,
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

pub const LIGHT: Colors = Colors {
    bg: rgb(0xF4F5F8),
    sidebar: rgb(0xE9ECF2),
    surface: rgb(0xFFFFFF),
    surface_alt: rgb(0xEEF1F6),
    border: rgb(0xCDD3DE),
    text: rgb(0x1A1F2B),
    muted: rgb(0x586174),
    primary: rgb(0x2455D9),
    on_primary: rgb(0xFFFFFF),
    primary_soft: rgb(0xDCE6FF),
    on_primary_soft: rgb(0x17358A),
    good: rgb(0x0E6B2C),
    good_soft: rgb(0xD7F2DF),
    bad: rgb(0xA8231B),
    bad_soft: rgb(0xFBE0DD),
    warn: rgb(0x7A4F00),
    warn_soft: rgb(0xFCEBC8),
    signal_good: rgb(0x128A3A),
    signal_bad: rgb(0xCF2F25),
    signal_warn: rgb(0xB06A00),
};

pub const DARK: Colors = Colors {
    bg: rgb(0x12151B),
    sidebar: rgb(0x171B22),
    surface: rgb(0x1D222B),
    surface_alt: rgb(0x2A313D),
    border: rgb(0x3A4351),
    text: rgb(0xE9ECF2),
    muted: rgb(0xA9B2C1),
    primary: rgb(0x6D9CFF),
    on_primary: rgb(0x0A1226),
    primary_soft: rgb(0x28365C),
    on_primary_soft: rgb(0xCADBFF),
    good: rgb(0x6FD99A),
    good_soft: rgb(0x173A27),
    bad: rgb(0xFF9890),
    bad_soft: rgb(0x4A2220),
    warn: rgb(0xF0BC57),
    warn_soft: rgb(0x453514),
    signal_good: rgb(0x3FCB7A),
    signal_bad: rgb(0xFF6B60),
    signal_warn: rgb(0xF0BC57),
};

pub fn colors(theme: &Theme) -> Colors {
    if theme.extended_palette().is_dark {
        DARK
    } else {
        LIGHT
    }
}

/// The theme for a colour set: iced's own widgets (toggler, scrollbar) take their accents
/// from it.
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

pub fn card(t: &Theme) -> container::Style {
    let c = colors(t);
    container::Style {
        text_color: Some(c.text),
        background: Some(Background::Color(c.surface)),
        border: border::rounded(12).width(1).color(c.border),
        ..Default::default()
    }
}

/// A quieter box inside a card (the code block, the selected log line's detail).
pub fn inset(t: &Theme) -> container::Style {
    let c = colors(t);
    container::Style {
        text_color: Some(c.text),
        background: Some(Background::Color(c.surface_alt)),
        border: border::rounded(8).width(1).color(c.border),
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

fn tone_colors(c: &Colors, tone: Tone) -> (Color, Color) {
    match tone {
        Tone::Good => (c.good_soft, c.good),
        Tone::Bad => (c.bad_soft, c.bad),
        Tone::Warn => (c.warn_soft, c.warn),
        Tone::Neutral => (c.surface_alt, c.muted),
        Tone::Accent => (c.primary_soft, c.on_primary_soft),
    }
}

/// A small rounded label: "Allowed", "Blocked", "Not found".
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

/// The notice bar at the top of a screen.
pub fn banner(tone: Tone) -> impl Fn(&Theme) -> container::Style {
    move |t| {
        let c = colors(t);
        let (bg, fg) = tone_colors(&c, tone);
        container::Style {
            text_color: Some(fg),
            background: Some(Background::Color(bg)),
            border: Border {
                color: fg,
                width: 1.0,
                radius: 10.0.into(),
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
                Tone::Accent => c.primary,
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

pub fn primary(t: &Theme, status: button::Status) -> button::Style {
    let c = colors(t);
    match status {
        button::Status::Active => base_button(c.primary, c.on_primary, border::rounded(8)),
        button::Status::Hovered | button::Status::Pressed => base_button(
            mix(c.primary, c.on_primary, 0.15),
            c.on_primary,
            border::rounded(8),
        ),
        // Clearly inert: flat, bordered, muted text. Never the filled blue.
        button::Status::Disabled => base_button(
            c.surface_alt,
            c.muted,
            border::rounded(8).width(1).color(c.border),
        ),
    }
}

pub fn secondary(t: &Theme, status: button::Status) -> button::Style {
    let c = colors(t);
    let edge = border::rounded(8).width(1).color(c.border);
    match status {
        button::Status::Active => base_button(c.surface, c.text, edge),
        button::Status::Hovered => base_button(c.surface_alt, c.text, edge),
        button::Status::Pressed => base_button(c.border, c.text, edge),
        button::Status::Disabled => base_button(c.surface_alt, c.muted, edge),
    }
}

pub fn danger(t: &Theme, status: button::Status) -> button::Style {
    let c = colors(t);
    let edge = border::rounded(8).width(1).color(c.bad);
    match status {
        button::Status::Active => base_button(c.surface, c.bad, edge),
        button::Status::Hovered | button::Status::Pressed => base_button(c.bad_soft, c.bad, edge),
        button::Status::Disabled => base_button(c.surface_alt, c.muted, edge),
    }
}

/// The filled red button of a confirm dialog.
pub fn danger_solid(t: &Theme, status: button::Status) -> button::Style {
    let c = colors(t);
    match status {
        button::Status::Active => base_button(c.bad, c.surface, border::rounded(8)),
        button::Status::Hovered | button::Status::Pressed => {
            base_button(mix(c.bad, c.text, 0.15), c.surface, border::rounded(8))
        }
        button::Status::Disabled => base_button(
            c.surface_alt,
            c.muted,
            border::rounded(8).width(1).color(c.border),
        ),
    }
}

/// Rows and tabs: ghost until hovered, tinted when selected.
pub fn flat(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |t, status| {
        let c = colors(t);
        let (bg, fg) = match (selected, status) {
            (true, _) => (c.primary_soft, c.on_primary_soft),
            (false, button::Status::Hovered | button::Status::Pressed) => (c.surface_alt, c.text),
            (false, _) => (Color::TRANSPARENT, c.text),
        };
        base_button(bg, fg, border::rounded(8))
    }
}

/// Which of the segmented buttons is on.
pub fn segment(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |t, status| {
        let c = colors(t);
        let edge = border::rounded(8)
            .width(1)
            .color(if selected { c.primary } else { c.border });
        let (bg, fg) = match (selected, status) {
            (true, _) => (c.primary_soft, c.on_primary_soft),
            (false, button::Status::Hovered | button::Status::Pressed) => (c.surface_alt, c.text),
            (false, _) => (c.surface, c.text),
        };
        base_button(bg, fg, edge)
    }
}

// ---- inputs --------------------------------------------------------------------------

pub fn input(t: &Theme, status: text_input::Status) -> text_input::Style {
    let c = colors(t);
    let focused = matches!(status, text_input::Status::Focused { .. });
    let disabled = matches!(status, text_input::Status::Disabled);
    text_input::Style {
        background: Background::Color(if disabled { c.surface_alt } else { c.surface }),
        border: border::rounded(8)
            .width(if focused { 2 } else { 1 })
            .color(if focused { c.primary } else { c.border }),
        icon: c.muted,
        placeholder: c.muted,
        value: c.text,
        selection: c.primary_soft,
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
    /// themes. Covers the spike's two complaints: dim green and dim muted text in dark mode.
    #[test]
    fn text_is_readable_in_both_themes() {
        for (name, c) in [("light", LIGHT), ("dark", DARK)] {
            let mut pairs = vec![];
            for surface in [c.bg, c.sidebar, c.surface, c.surface_alt] {
                pairs.push(("text", c.text, surface));
                pairs.push(("muted", c.muted, surface));
                pairs.push(("good", c.good, surface));
                pairs.push(("bad", c.bad, surface));
                pairs.push(("warn", c.warn, surface));
                pairs.push(("accent", c.primary, surface));
            }
            pairs.push(("on_primary", c.on_primary, c.primary));
            pairs.push(("on_primary_soft", c.on_primary_soft, c.primary_soft));
            pairs.push(("good pill", c.good, c.good_soft));
            pairs.push(("bad pill", c.bad, c.bad_soft));
            pairs.push(("warn pill", c.warn, c.warn_soft));
            pairs.push(("muted pill", c.muted, c.surface_alt));
            for (what, fg, bg) in pairs {
                let ratio = contrast(fg, bg);
                assert!(
                    ratio >= 4.5,
                    "{name} {what}: contrast {ratio:.2} is below 4.5"
                );
            }
        }
    }

    /// The status dots are shapes: 3:1 against every surface they sit on, and they must
    /// not be the same colour as the text greens (the light one read as near-black).
    #[test]
    fn the_status_dots_stand_out_from_every_surface() {
        for (name, c) in [("light", LIGHT), ("dark", DARK)] {
            for surface in [c.bg, c.sidebar, c.surface, c.surface_alt] {
                for (what, dot) in [
                    ("good", c.signal_good),
                    ("bad", c.signal_bad),
                    ("warn", c.signal_warn),
                ] {
                    let ratio = contrast(dot, surface);
                    assert!(
                        ratio >= 3.0,
                        "{name} {what} dot: contrast {ratio:.2} is below 3"
                    );
                }
            }
        }
        // In the light theme the dot is a clearer green than the text green, which is
        // dark enough to read but looks black at dot size.
        let bright = |c: Color| c.g - c.r.max(c.b);
        assert!(bright(LIGHT.signal_good) > bright(LIGHT.good));
    }

    #[test]
    fn the_theme_is_picked_by_whether_it_is_dark() {
        assert!(!theme_for(false).extended_palette().is_dark);
        assert!(theme_for(true).extended_palette().is_dark);
        assert_eq!(colors(&theme_for(true)).bg, DARK.bg);
        assert_eq!(colors(&theme_for(false)).bg, LIGHT.bg);
    }
}
