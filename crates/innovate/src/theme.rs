//! Innovate's look: graphite surfaces, one periwinkle accent, and colour kept for meaning.

use innovate_core::aspire::{AppHostState, Condition};
use innovate_core::docker::{Container, ContainerState, Health};
use innovate_core::telemetry::Severity;
use rune::{Color, oklch};
use rune_kit::{Kit, KitExt, PaletteSeed};

/// Colours Innovate adds to the kit: which tool a thing comes from, and a chart palette.
#[derive(Clone, Copy, Debug)]
pub struct Tokens {
    pub aspire: Color,
    pub docker: Color,
    /// Distinct hues for series and services, in the order to use them.
    pub series: [Color; 8],
}

impl KitExt for Tokens {
    fn derive(kit: &Kit) -> Self {
        // Equal lightness and chroma, so no series shouts. Hues avoid red, which means failure.
        let (l, c) = if kit.dark { (0.74, 0.125) } else { (0.56, 0.145) };
        Self {
            aspire: oklch(l, 0.15, 300.0),
            docker: oklch(l, 0.13, 240.0),
            series: [275.0, 195.0, 75.0, 330.0, 150.0, 240.0, 50.0, 115.0].map(|h| oklch(l, c, h)),
        }
    }
}

pub fn kit(dark: bool) -> Kit {
    let seed = if dark {
        PaletteSeed { bg: Color::srgb(0x0f1013), fg: Color::srgb(0xeceef2), accent: Color::srgb(0x8f98ff) }
    } else {
        PaletteSeed { bg: Color::srgb(0xffffff), fg: Color::srgb(0x17181d), accent: Color::srgb(0x4f57e0) }
    };
    let mut k = Kit::from_palette(seed);
    let c = &mut k.c;
    // The sidebar and window sit a step behind the panel, so the panel reads as the page.
    c.bg_deep = if dark { Color::srgb(0x08090b) } else { Color::srgb(0xf4f5f7) };
    c.page = c.bg_deep;
    // The derived knob is the text colour, which is near black on a light theme's switch.
    [c.knob, c.knob_on] = [Color::WHITE; 2];
    if !dark {
        // The derived surfaces take the accent's tint, which looks blue beside white.
        [c.layer_01, c.layer_02, c.layer_03, c.layer_04] = [0xf7f7f9, 0xf0f1f3, 0xe6e7eb, 0xd9dbe0].map(Color::srgb);
        c.text_muted = Color::srgb(0x5d616b);
    }
    k
}

pub fn tokens(k: &Kit) -> Tokens {
    *k.ext::<Tokens>()
}

/// A steady colour for a named thing, so a service is the same hue on every page.
pub fn series_colour(k: &Kit, name: &str) -> Color {
    let series = tokens(k).series;
    let hash = name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    series[(hash % series.len() as u64) as usize]
}

/// What a status dot says. One mapping for the whole app, so green always means the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Good,
    Busy,
    Warn,
    Bad,
    Idle,
}

impl Tone {
    pub fn colour(self, k: &Kit) -> Color {
        match self {
            Self::Good => k.c.success.icon,
            Self::Busy => k.c.text_accent,
            Self::Warn => k.c.warning.icon,
            Self::Bad => k.c.danger.icon,
            Self::Idle => k.c.icon_faint,
        }
    }
}

impl From<Condition> for Tone {
    fn from(c: Condition) -> Self {
        match c {
            Condition::Healthy => Self::Good,
            Condition::Pending => Self::Busy,
            Condition::Degraded => Self::Warn,
            Condition::Failed => Self::Bad,
            Condition::Idle => Self::Idle,
        }
    }
}

impl From<AppHostState> for Tone {
    fn from(s: AppHostState) -> Self {
        match s {
            AppHostState::Running => Self::Good,
            AppHostState::Starting | AppHostState::Stopping => Self::Busy,
            AppHostState::Failed => Self::Bad,
            AppHostState::Stopped => Self::Idle,
        }
    }
}

impl From<Severity> for Tone {
    fn from(s: Severity) -> Self {
        match s {
            Severity::Critical | Severity::Error => Self::Bad,
            Severity::Warning => Self::Warn,
            Severity::Information => Self::Busy,
            Severity::Debug | Severity::Trace => Self::Idle,
        }
    }
}

/// A container's state in a word or two, with the health check's verdict when it has bad news.
pub fn container_label(c: &Container) -> &'static str {
    match (c.state, c.health) {
        (ContainerState::Running, Some(Health::Unhealthy)) => "Unhealthy",
        (ContainerState::Running, Some(Health::Starting)) => "Starting",
        _ => c.state.label(),
    }
}

pub fn container_tone(c: &Container) -> Tone {
    match (c.state, c.health) {
        (ContainerState::Running, Some(Health::Unhealthy)) => Tone::Bad,
        (ContainerState::Running, Some(Health::Starting)) => Tone::Busy,
        (ContainerState::Running, _) => Tone::Good,
        (ContainerState::Restarting | ContainerState::Removing, _) => Tone::Busy,
        (ContainerState::Paused, _) => Tone::Warn,
        (ContainerState::Dead, _) => Tone::Bad,
        (ContainerState::Created | ContainerState::Exited, _) => Tone::Idle,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_meets_wcag_aa_on_every_surface_it_sits_on() {
        for dark in [true, false] {
            let k = kit(dark);
            for (name, ink) in [("base", k.c.text_base), ("muted", k.c.text_muted), ("accent", k.c.text_accent)] {
                for surface in [k.c.page, k.c.bg_base, k.c.layer_01] {
                    let (a, b) = (ink.luminance(), surface.luminance());
                    let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                    assert!(ratio >= 4.5, "{name} text is {ratio:.2}:1 (dark: {dark})");
                }
            }
        }
    }
}
