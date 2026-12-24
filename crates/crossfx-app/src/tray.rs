//! The system tray, as a StatusNotifierItem.
//!
//! Port of `FxSystemTrayView` (`fxsound/Source/GUI/FxSystemTrayView.cpp`, 477 lines): the icon's
//! four states (`:90-111`), the tooltip (`:78-84`), the left-click toggle (`:446-455`) and the
//! whole context menu (`showContextMenu`, `:216-330`) — for two lanes (0.4.0 design §1.4): a
//! preset submenu per direction, a device submenu per direction with an `Off` row that detaches
//! the lane, and a tooltip with a line per lane.
//!
//! # Why `ksni` and not an X11 tray
//!
//! `Shell_NotifyIcon` has no direct equivalent. The legacy X11 system tray (XEmbed,
//! `_NET_SYSTEM_TRAY_S<n>`) works by the panel *reparenting* the client's X window into the tray
//! container, and Wayland has no cross-client window embedding at all; modern Wayland panels
//! (waybar, Plasma 6, GNOME Shell) implement only the D-Bus StatusNotifierItem protocol. SNI is
//! also the better fit: it carries a structured menu model (DBusMenu), so CrossFX declares the
//! menu instead of drawing and positioning a popup by hand the way `showContextMenu` does
//! (`docs/spec/07-startup-tray.md` §5.8).
//!
//! # Deliberate departures
//!
//! 1. **Three icons, not four.** The original picks between a red and a blue "processing" icon
//!    depending on its own theme (`FxSystemTrayView.cpp:90-111`). A panel owns its own background
//!    and recolours symbolic icons itself, so keying tray artwork off *our* theme is wrong here;
//!    the four states collapse onto `io.github.blackixxce12.CrossFX-{off,on,processing}`
//!    (`docs/spec/07-startup-tray.md` §5.8). They are CrossFX's own icon, not the original's five
//!    bars: the wave-X of its application icon ([`crate::icon`]) without the tile, in grey, white
//!    and the icon's cyan.
//! 2. **The status stays `Active`.** §5.8 suggests carrying "processing" as
//!    `Status::NeedsAttention`, but that is the state a panel flashes or highlights, and audio
//!    playing is not an alert — it would blink for as long as music runs. `Status::Passive` is
//!    worse still: it asks panels to *hide* the item, and with the window hidden the tray is the
//!    only way back into the app.
//! 3. **The devices are always a submenu, one per direction.** The original inlines them behind a
//!    section header when there are five or fewer (`:339-348`); DBusMenu has no section header,
//!    and the special case only existed because a Win32 menu is cheap to build (§5.8). The
//!    playback devices keep the original's `Playback Device Select ▸`; the microphones have a
//!    `Recording Device Select ▸` of their own beside it (0.4.0 audit #32), where 0.4.0's first
//!    cut listed them under the playback item, where nobody looks for a microphone. Each submenu
//!    is a radio group that starts with `Off`, as each of the window's two combos does. Every
//!    device is selectable: a mono output is a valid target (U7 of the review of the original's
//!    changes), so the original's greying of devices with fewer than two channels (`:356-359`) is
//!    gone.
//! 6. **Longer device names, cut in the middle.** The original cuts a name after 30 characters
//!    (`getTruncatedText`, `:422-432`), and PipeWire's descriptions share their first thirty
//!    characters more often than not — "Family 17h/19h/1ah HD Audio Controller Analog Stereo" and
//!    "… Digital Stereo" both read "Family 17h/19h/1ah HD Audio...". Here a name keeps up to
//!    [`MENU_LABEL_MAX`] characters and loses its middle beyond that, where the card's name ends
//!    and before the profile or the port that tells two of its devices apart (0.4.0 audit #31).
//!    At «Как в оригинальном FxSound LLC» = Interface and above the playback devices are cut after
//!    30 again, as there ([`WINDOWS_LABEL_MAX`]).
//! 4. **Two preset submenus.** One per lane, each listing that lane's presets — the music presets
//!    and the voice presets — so the microphone's can be changed from the tray without the
//!    window, and without making the microphone the lane the window edits.
//! 5. **No Always On Top.** The original ticks it off the window (`:275-278`, `:320`); winit's
//!    Wayland
//!    backend ignores window levels, so the item would tick and change nothing. The hamburger
//!    menu dropped it for the same reason.
//!
//! # The icon without an icon theme
//!
//! A package installs the three icons under `hicolor/scalable/status/`, and a panel looks them up
//! by [`TrayIcon::name`]. A binary run from a build directory, or a panel that reads only
//! `IconPixmap`, gets nothing that way, so the same SVGs are compiled in and rasterised once at
//! start-up (`TrayPixmaps::rasterised`); the item offers both, and the host uses what it can.
//!
//! # Threading
//!
//! `ksni` runs the item on its own D-Bus task and every menu callback fires there, so a callback
//! must never block — `showContextMenu`'s `settings_dialog.runModalLoop()` (`:261-265`) has no
//! equivalent and must not grow one. Callbacks here only *send* a [`TrayCommand`], through a
//! [`crate::wake::WakingSender`] that wakes the GUI thread for it (0.4.0 design §12); the tray
//! holds a mirror of the model and the application pushes changes back through
//! [`TrayHandle::update`], which is exactly where the C++ calls `setStatus`
//! (`FxController.cpp:785`, `:1016`, `:2075`, `:2773`).
//!
//! # On Windows
//!
//! The model above — [`TrayState`], [`TrayCommand`], the icons, the labels — is the same, and the
//! item is the notification area's (`crate::win::tray`): `TrayHandle` and `spawn` there have the
//! API of the ones here, and everything that is StatusNotifierItem or `ksni` is Linux's alone.

#[cfg(target_os = "linux")]
use crate::wake::WakingSender;
use crossfx_core::i18n::{tr, tr_args};
use crossfx_core::{
    DeviceDirection, SpeedMode, ThemeMode, ThemePreset, WindowsLook, WindowsParity,
};
use crossfx_ui::speed::SpeedBadge;
#[cfg(target_os = "linux")]
use ksni::blocking::{Handle, TrayMethods as _};
#[cfg(target_os = "linux")]
use ksni::menu::{RadioGroup, RadioItem, StandardItem, SubMenu};
#[cfg(target_os = "linux")]
use ksni::{Category, Icon, MenuItem, Status, ToolTip, Tray};
#[cfg(target_os = "linux")]
use std::sync::Arc;
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(windows)]
pub use crate::win::tray::{TrayHandle, spawn};

/// The D-Bus / desktop identity of the application (`docs/spec/07-startup-tray.md` §1.5),
/// [`crossfx_core::identity::APP_ID`]. It has to match the `.desktop` file's basename and the
/// Wayland `app_id` for shells to associate the tray item with the window.
pub const APP_ID: &str = crossfx_core::identity::APP_ID;

/// Tray icon for "audio processing is off", the state of the original's `IDI_LOGO_GRAY`: the
/// wave-X in grey, `#6f6f6f`. The three names are [`APP_ID`] and a state, as the packages install
/// the icons.
pub const ICON_OFF: &str = "io.github.blackixxce12.CrossFX-off";
/// Tray icon for "on but idle", the state of the original's `IDI_LOGO_WHITE`: the wave-X in white.
pub const ICON_ON: &str = "io.github.blackixxce12.CrossFX-on";
/// Tray icon for "on and audio is flowing", the state of the original's
/// `IDI_LOGO_BLUE`/`IDI_LOGO_RED`: the wave-X in the cyan of CrossFX's icon, `#2dd4e6`.
pub const ICON_PROCESSING: &str = "io.github.blackixxce12.CrossFX-processing";

/// The three icons as the packages install them, compiled in to be drawn where no icon theme has
/// them: the Linux tray's pixmaps (`TrayPixmaps::rasterised`), the Windows notification area and
/// its toasts.
const SVG_OFF: &[u8] =
    include_bytes!("../../../assets/icons/status/io.github.blackixxce12.CrossFX-off.svg");
const SVG_ON: &[u8] =
    include_bytes!("../../../assets/icons/status/io.github.blackixxce12.CrossFX-on.svg");
const SVG_PROCESSING: &[u8] =
    include_bytes!("../../../assets/icons/status/io.github.blackixxce12.CrossFX-processing.svg");

/// The pixel sizes each icon is rasterised at: the panel sizes in common use, 16 to 64 pixels,
/// so a host picks one that needs no scaling rather than blurring one that does.
pub const PIXMAP_SIZES: [u32; 6] = [16, 22, 24, 32, 48, 64];

/// Device names longer than this many characters lose their middle to an ellipsis (0.4.0 audit #31,
/// departure 6 in the module docs). The original's `getTruncatedText(name, 30)`
/// (`FxSystemTrayView.cpp:353`, `:422-432`) cut the end off at 30, which is where PipeWire's
/// descriptions start to differ.
pub const MENU_LABEL_MAX: usize = 60;

/// What the original cuts a playback device's name to: its first 27 characters and `...`
/// (`getTruncatedText(name, 30)`, `FxSystemTrayView.cpp:353`, `:422-432`). The tray does so again
/// at «Как в оригинальном FxSound LLC» = Interface and above ([`TrayState::windows_parity`]); the
/// recording submenu, which only CrossFX has, keeps [`MENU_LABEL_MAX`].
pub const WINDOWS_LABEL_MAX: usize = 30;

/// Which of the three icons the item is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TrayIcon {
    /// Power off.
    Off,
    /// Power on, no audio flowing.
    On,
    /// Power on and audio flowing — the 5-sample / 500 ms hysteresis in
    /// `FxController::timerCallback` (`:2061-2088`) decides this, not the tray.
    Processing,
}

impl TrayIcon {
    /// Every icon, in the order of the fields of the Linux tray's pixmaps (`TrayPixmaps`).
    pub const ALL: [Self; 3] = [Self::Off, Self::On, Self::Processing];

    /// The state machine of `FxSystemTrayView::setStatus` (`:90-111`), with the theme split
    /// collapsed as described in the module docs.
    #[must_use]
    pub const fn of(power: bool, processing: bool) -> Self {
        match (power, processing) {
            (false, _) => Self::Off,
            (true, false) => Self::On,
            (true, true) => Self::Processing,
        }
    }

    /// The freedesktop icon name, installed under `hicolor/*/status/`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Off => ICON_OFF,
            Self::On => ICON_ON,
            Self::Processing => ICON_PROCESSING,
        }
    }

    /// The SVG a package installs under [`TrayIcon::name`], as compiled in.
    #[must_use]
    pub const fn svg(self) -> &'static [u8] {
        match self {
            Self::Off => SVG_OFF,
            Self::On => SVG_ON,
            Self::Processing => SVG_PROCESSING,
        }
    }
}

/// Pre-rendered ARGB32 icons, for panels that do not look names up in the icon theme.
///
/// `ksni::Icon` is **ARGB32 in network byte order**, not RGBA
/// (`docs/api/linux-desktop-crates.md` §2.4), with straight alpha, and several sizes may be
/// supplied at once. Empty, the panel resolves [`TrayIcon::name`] alone.
#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Default)]
pub struct TrayPixmaps {
    pub off: Vec<Icon>,
    pub on: Vec<Icon>,
    pub processing: Vec<Icon>,
    /// Each icon with each speed badge ([`draw_badge`]), at the same sizes: the speed modes' mark
    /// while remembering is on (design §5.2).
    pub badged: Vec<((TrayIcon, SpeedBadge), Vec<Icon>)>,
}

#[cfg(target_os = "linux")]
impl TrayPixmaps {
    /// The three compiled-in icons at every one of [`PIXMAP_SIZES`] — once, at start-up, since the
    /// icon changes with every song that starts or stops and rasterising is not free.
    #[must_use]
    pub fn rasterised() -> Self {
        let at_every_size = |icon: TrayIcon| -> Vec<Icon> {
            PIXMAP_SIZES
                .iter()
                .filter_map(|&size| rasterise(icon.svg(), size))
                .collect()
        };
        let badged = TrayIcon::ALL
            .into_iter()
            .flat_map(|icon| [SpeedBadge::Down, SpeedBadge::Up].map(|badge| (icon, badge)))
            .map(|(icon, badge)| {
                let icons = PIXMAP_SIZES
                    .iter()
                    .filter_map(|&size| argb(&badged_rgba(icon, size, Some(badge))?, size))
                    .collect();
                ((icon, badge), icons)
            })
            .collect();
        Self {
            off: at_every_size(TrayIcon::Off),
            on: at_every_size(TrayIcon::On),
            processing: at_every_size(TrayIcon::Processing),
            badged,
        }
    }

    /// The pixmaps of `icon` with `badge`, or the plain ones without.
    #[must_use]
    pub fn for_badged(&self, icon: TrayIcon, badge: Option<SpeedBadge>) -> &[Icon] {
        let Some(badge) = badge else {
            return self.for_icon(icon);
        };
        self.badged
            .iter()
            .find(|(key, _)| *key == (icon, badge))
            .map_or(&[], |(_, icons)| icons.as_slice())
    }

    #[must_use]
    pub fn for_icon(&self, icon: TrayIcon) -> &[Icon] {
        match icon {
            TrayIcon::Off => &self.off,
            TrayIcon::On => &self.on,
            TrayIcon::Processing => &self.processing,
        }
    }
}

/// `svg` drawn into a `size` × `size` square, centred and scaled to fit without distortion, as
/// straight-alpha ARGB32 in network byte order. `None` when the SVG cannot be read.
#[cfg(target_os = "linux")]
#[must_use]
pub fn rasterise(svg: &[u8], size: u32) -> Option<Icon> {
    // tiny-skia keeps premultiplied RGBA and hands back straight RGBA; the item wants A, R, G, B.
    argb(&render(svg, size)?.take_demultiplied(), size)
}

/// Straight RGBA `size` pixels square as the item's ARGB32 in network byte order.
#[cfg(target_os = "linux")]
fn argb(rgba: &[u8], size: u32) -> Option<Icon> {
    let data = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|&[r, g, b, a]| [a, r, g, b])
        .collect();
    Some(Icon {
        width: i32::try_from(size).ok()?,
        height: i32::try_from(size).ok()?,
        data,
    })
}

/// `svg` drawn into a `size` × `size` square, centred and scaled to fit without distortion — the
/// drawing of the Linux tray's pixmaps (`rasterise`) — as straight-alpha RGBA: what the Windows
/// notification area takes. `None` when the SVG cannot be read.
#[must_use]
pub fn rasterise_rgba(svg: &[u8], size: u32) -> Option<Vec<u8>> {
    Some(render(svg, size)?.take_demultiplied())
}

/// [`rasterise_rgba`]'s drawing as a PNG file's bytes: the icon a Windows toast is shown with.
#[cfg(windows)]
#[must_use]
pub fn rasterise_png(svg: &[u8], size: u32) -> Option<Vec<u8>> {
    render(svg, size)?.encode_png().ok()
}

/// `svg` drawn into a `size` × `size` square, centred and scaled to fit without distortion: the
/// tray's icons and the application's (`crate::icon`).
pub(crate) fn render(svg: &[u8], size: u32) -> Option<tiny_skia::Pixmap> {
    let tree =
        usvg::Tree::from_data(svg, &usvg::Options::default(), &usvg::Resolvers::default()).ok()?;
    let (width, height) = (tree.size().width(), tree.size().height());
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let mut pixmap = tiny_skia::Pixmap::new(size, size)?;
    let side = size as f32;
    let scale = side / width.max(height);
    let transform = tiny_skia::Transform::from_scale(scale, scale)
        .post_translate((side - width * scale) / 2.0, (side - height * scale) / 2.0);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Some(pixmap)
}

/// The badge's disc: CrossFX's cyan, the processing icon's.
const BADGE_FILL: [u8; 3] = [0x2d, 0xd4, 0xe6];
/// The badge's arrow and rim: near black, so that the mark reads on a light and a dark panel.
const BADGE_INK: [u8; 3] = [0x10, 0x10, 0x10];

/// The square the badge covers in an icon `size` pixels square: its lower right corner, a little
/// more than half the side (design §5.2: "a small mark in its lower corner").
#[must_use]
pub const fn badge_corner(size: u32) -> (u32, u32) {
    let side = (size * 9).div_ceil(16);
    (size - side, side)
}

/// Draw `badge` into `rgba`, a straight-alpha RGBA icon `size` pixels square: a cyan disc with a
/// dark rim in the lower right corner ([`badge_corner`]), an arrow in it — down for the slowed
/// modes, up for Speed. Drawn into the pixels, never a font glyph (design §5.2), anti-aliased
/// by four-by-four supersampling, and composited over what is there. Nothing outside the corner
/// changes. A buffer of another length is left as it is.
pub fn draw_badge(rgba: &mut [u8], size: u32, badge: SpeedBadge) {
    if size == 0 || rgba.len() != (size as usize).pow(2) * 4 {
        return;
    }
    let (start, side) = badge_corner(size);
    #[allow(clippy::cast_precision_loss)]
    let (origin, side_f) = (start as f32, side as f32);
    let radius = side_f / 2.0;
    let (cx, cy) = (origin + radius, origin + radius);
    // The rim's width: a pixel at the small sizes, a little more at the large ones.
    let rim = (side_f / 12.0).max(1.0);
    let flip = match badge {
        SpeedBadge::Down => 1.0,
        SpeedBadge::Up => -1.0,
    };
    let inside_arrow = |x: f32, y: f32| -> bool {
        // In the arrow's own frame, y grows towards its point.
        let (dx, dy) = ((x - cx) / radius, flip * (y - cy) / radius);
        let head = (-0.05..=0.62).contains(&dy) && dx.abs() <= 0.58 * (0.62 - dy) / 0.67;
        let stem = (-0.62..=-0.05).contains(&dy) && dx.abs() <= 0.2;
        head || stem
    };
    const SAMPLES: u32 = 4;
    for py in start..size {
        for px in start..size {
            let (mut fill, mut ink) = (0_u32, 0_u32);
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    #[allow(clippy::cast_precision_loss)]
                    let (x, y) = (
                        px as f32 + (sx as f32 + 0.5) / SAMPLES as f32,
                        py as f32 + (sy as f32 + 0.5) / SAMPLES as f32,
                    );
                    let distance = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
                    if distance > radius {
                        continue;
                    }
                    if distance > radius - rim || inside_arrow(x, y) {
                        ink += 1;
                    } else {
                        fill += 1;
                    }
                }
            }
            let total = SAMPLES * SAMPLES;
            if fill + ink == 0 {
                continue;
            }
            let at = ((py * size + px) * 4) as usize;
            let pixel = &mut rgba[at..at + 4];
            // "Over", in straight alpha: the badge's colour, weighted by its coverage, over the
            // icon's pixel.
            #[allow(clippy::cast_precision_loss)]
            let coverage = (fill + ink) as f32 / total as f32;
            let colour: [f32; 3] = std::array::from_fn(|channel| {
                (f32::from(BADGE_FILL[channel]) * fill as f32
                    + f32::from(BADGE_INK[channel]) * ink as f32)
                    / (fill + ink) as f32
            });
            let below = f32::from(pixel[3]) / 255.0;
            let alpha = coverage + below * (1.0 - coverage);
            for channel in 0..3 {
                let value = (colour[channel] * coverage
                    + f32::from(pixel[channel]) * below * (1.0 - coverage))
                    / alpha;
                // In range by construction; the cast rounds a value in 0..=255.
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                {
                    pixel[channel] = value.round().clamp(0.0, 255.0) as u8;
                }
            }
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            {
                pixel[3] = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

/// `icon` drawn `size` pixels square as straight-alpha RGBA, with `badge` in its corner if any:
/// what both trays show.
#[must_use]
pub fn badged_rgba(icon: TrayIcon, size: u32, badge: Option<SpeedBadge>) -> Option<Vec<u8>> {
    let mut rgba = rasterise_rgba(icon.svg(), size)?;
    if let Some(badge) = badge {
        draw_badge(&mut rgba, size, badge);
    }
    Some(rgba)
}

/// One row of a preset submenu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayPreset {
    pub name: String,
    /// `true` for a preset that ships with the app (`FxModel::PresetType::AppPreset`); the menu
    /// puts a separator where this changes (`FxSystemTrayView.cpp:238-242`).
    pub factory: bool,
    /// Unsaved changes; shown as a trailing ` *` (`:231`).
    pub modified: bool,
}

/// One row of the device submenu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayDevice {
    /// The friendly name, untruncated; [`MENU_LABEL_MAX`] is applied when the menu is built.
    pub name: String,
    /// The device's `node.name`, which a pick carries back ([`TrayCommand::SelectDevice`]).
    pub node_name: String,
    /// Playback or capture device: which lane's group the row is in.
    pub direction: DeviceDirection,
}

/// One lane as the tray draws it: its presets and its device.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrayLane {
    /// The lane's presets, factory ones first, as its picker lists them.
    pub presets: Vec<TrayPreset>,
    /// Index into `presets`.
    pub selected_preset: Option<usize>,
    /// The lane's device, as an index into [`TrayState::devices`]; `None` while the lane is off,
    /// or on a device the list does not carry right now.
    pub device: Option<usize>,
    /// The name of the device the lane is on while the list does not carry it — a Bluetooth
    /// headset between profiles, the moments before the first list. The tooltip names it, and
    /// neither `Off` nor any row is ticked: the lane is not off.
    pub unlisted: Option<String>,
}

/// The speed modes as the tray shows them (item 3.10, `speed-modes/design.md` §3.3, §5.2): the
/// «Режим скорости» submenu, the tooltip's line and the icon's badge. Rates are whole hundredths
/// ([`crossfx_ui::speed::hundredths`]), so that the mirror compares exactly.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TraySpeed {
    /// The speed modes are hidden (the opt-out of 9.15 b, or «Like the original FxSound LLC» =
    /// Everything): no submenu, no line, no badge.
    pub hidden: bool,
    /// The selected mode: the submenu's checked row.
    pub mode: SpeedMode,
    /// The selected mode's rate, `None` for Normal: the checked quick-value row.
    pub rate: Option<u32>,
    /// «Wider speed range (0.25×–4×)»: the quick values are that range's.
    pub wide: bool,
    /// The mode in effect: Normal with the power off. The tooltip's line and the badge follow it.
    pub effective: SpeedMode,
    /// «Запоминать режим скорости после перезапуска»: the badge is shown only while it is on.
    pub remember: bool,
    /// No browser script has ever connected, or the one that did does not answer
    /// ([`crossfx_ui::state::BrowserSummary::script_missing`]): the modes that need one are greyed,
    /// and the submenu offers to install it.
    pub script_missing: bool,
}

impl TraySpeed {
    /// The icon's badge (design §5.2, the owner's answers 9.5 and 9.N3 a): while remembering is on
    /// and the mode in effect is not Normal; never while the speed modes are hidden.
    #[must_use]
    pub const fn badge(&self) -> Option<SpeedBadge> {
        if self.hidden {
            return None;
        }
        SpeedBadge::of(self.remember, self.effective)
    }

    /// The tooltip's line for the mode in effect, while it is not Normal: «Режим скорости:
    /// Замедленный, 0,85×». The rate is the effective mode's, which is the selected one's whenever
    /// the mode in effect is not Normal.
    #[must_use]
    pub fn line(&self) -> Option<String> {
        if self.hidden {
            return None;
        }
        crossfx_ui::speed::tray_line(
            self.effective,
            self.rate.map(crossfx_ui::speed::from_hundredths),
        )
    }
}

/// One row of the «Режим скорости» submenu, before a tray makes it a menu item of its own kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpeedRow {
    /// A mode or a rate, ticked when it is the one in use.
    Check {
        label: String,
        checked: bool,
        command: TrayCommand,
    },
    /// A mode that needs the browser script while none is there (`script_missing`). The trays show it
    /// disabled, since a tray menu cannot say why; the Lite menu's still takes a click, which the
    /// window answers with a notice ([`crate::app::App::set_speed_mode_from_the_window`]).
    Greyed { label: String, command: TrayCommand },
    /// «Установить скрипт для браузера…», while modes are greyed: what the trays offer in place of
    /// that notice.
    Install { label: String },
    /// Between the modes, the install row and the rates.
    Separator,
}

/// The «Режим скорости» submenu of both trays (design §5.2): the four modes, the selected one
/// ticked; then, for a rate mode, a separator and its quick values, the current one ticked and a
/// rate that is no quick value one extra ticked row in its place ([`crossfx_ui::speed::quick_rows_in`]).
/// While no browser script is there (`script_missing`), the rate modes but the selected one are greyed, and
/// the install row follows the modes. Empty while the speed modes are hidden.
#[must_use]
pub fn speed_rows(speed: &TraySpeed) -> Vec<SpeedRow> {
    if speed.hidden {
        return Vec::new();
    }
    let mut rows: Vec<SpeedRow> = SpeedMode::ALL
        .into_iter()
        .map(|mode| {
            let label = tr(mode.label());
            let checked = speed.mode == mode;
            let command = TrayCommand::SetSpeedMode(mode);
            if speed.script_missing && mode.is_rate_mode() && !checked {
                SpeedRow::Greyed { label, command }
            } else {
                SpeedRow::Check {
                    label,
                    checked,
                    command,
                }
            }
        })
        .collect();
    if speed.script_missing {
        rows.push(SpeedRow::Separator);
        rows.push(SpeedRow::Install {
            label: tr("Install the browser script…"),
        });
    }
    let quick = crossfx_ui::speed::quick_rows_in(
        speed.mode,
        speed.rate.map(crossfx_ui::speed::from_hundredths),
        speed.wide,
    );
    if !quick.is_empty() {
        rows.push(SpeedRow::Separator);
        rows.extend(quick.into_iter().map(|(rate, checked)| SpeedRow::Check {
            label: crossfx_ui::speed::rate_text(rate),
            checked,
            command: TrayCommand::SetSpeedRate(speed.mode, crossfx_ui::speed::hundredths(rate)),
        }));
    }
    rows
}

/// The speed modes' submenu, by its label.
pub(crate) fn speed_menu_label() -> String {
    tr("Speed mode")
}

/// The tray's mirror of the model.
///
/// Everything the menu and the tooltip need, and nothing else. The application owns the real
/// state; this copy is refreshed with [`TrayHandle::update`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayState {
    /// `FxModel::getPowerState()`.
    pub power: bool,
    /// `FxController::audio_process_on_`.
    pub processing: bool,
    /// The stored dark/light mode, used when the effective preset is `Default`.
    pub theme: ThemeMode,
    /// The chosen global theme preset ([`TrayState::effective_theme_preset`] applies parity).
    pub theme_preset: ThemePreset,
    /// The speakers' lane.
    pub output: TrayLane,
    /// The microphone's lane.
    pub input: TrayLane,
    /// Every device, outputs and inputs, in the order the lanes rank them.
    pub devices: Vec<TrayDevice>,
    /// The UI language the labels were built in, so a switch re-sends the menu.
    pub language: String,
    /// The level of «Как в оригинальном FxSound LLC» in force: from Interface on, the playback
    /// devices' rows are cut as the original cuts them ([`WINDOWS_LABEL_MAX`], 0.4.0 audit #31).
    pub windows_parity: WindowsParity,
    /// Whether the microphone is hidden (`App::microphone_hidden`): the application then hands
    /// the tray no microphone, no voice presets and an empty input lane, and the tooltip has no
    /// `Input:` line.
    pub microphone_hidden: bool,
    /// On Windows, no virtual cable is installed for the microphone: its devices are greyed, with a
    /// row that opens VB-CABLE's page under them, as the speed modes have their install row.
    pub microphone_needs_cable: bool,
    /// The speed modes ([`TraySpeed`]).
    pub speed: TraySpeed,
    /// Why the sound is not processed although CrossFX is on, in the selector's status words
    /// (Windows; the driver design §4.6, §4.7): the device in exclusive use, another user's
    /// CrossFX, or the original FxSound running (`App::tray_trouble`). Translated; `None` when
    /// nothing stands in the way.
    pub trouble: Option<String>,
    /// On Windows, while an application's own preset is in force, its display name: the tooltip
    /// adds `preset · application` beside the ticked preset (item 3.6, design S §6).
    pub rule_app: Option<String>,
}

impl Default for TrayState {
    fn default() -> Self {
        Self {
            // `Settings.cpp:31` ships `power = 1`, so the tray starts the way a fresh install does.
            power: true,
            processing: false,
            theme: ThemeMode::default(),
            theme_preset: ThemePreset::default(),
            output: TrayLane::default(),
            input: TrayLane::default(),
            devices: Vec::new(),
            language: String::new(),
            windows_parity: WindowsParity::Off,
            microphone_hidden: false,
            microphone_needs_cable: false,
            speed: TraySpeed::default(),
            trouble: None,
            rule_app: None,
        }
    }
}

impl TrayState {
    /// One lane.
    #[must_use]
    pub const fn lane(&self, direction: DeviceDirection) -> &TrayLane {
        match direction {
            DeviceDirection::Output => &self.output,
            DeviceDirection::Input => &self.input,
        }
    }

    /// One lane's device, if the lane is on and its index still points at a device of its
    /// direction.
    #[must_use]
    pub fn device(&self, direction: DeviceDirection) -> Option<&TrayDevice> {
        self.lane(direction)
            .device
            .and_then(|at| self.devices.get(at))
            .filter(|device| device.direction == direction)
    }

    /// The preset that colours the window: the chosen one, or `Default` at «Like the original
    /// FxSound LLC» = Interface and above, where the palette gives it way
    /// ([`WindowsLook::Palette`], the same rule as `App::palette`).
    #[must_use]
    pub const fn effective_theme_preset(&self) -> ThemePreset {
        if self.windows_parity.windows_look(WindowsLook::Palette) {
            ThemePreset::Default
        } else {
            self.theme_preset
        }
    }

    /// The mode the window is actually drawn in: every custom preset is dark-only, so the
    /// stored dark/light mode only counts while the effective preset is `Default`.
    #[must_use]
    pub const fn effective_theme_mode(&self) -> ThemeMode {
        if self.effective_theme_preset().is_default() {
            self.theme
        } else {
            ThemeMode::Dark
        }
    }

    /// Whether the tray offers the Dark and Light theme rows. They are hidden while a custom
    /// preset colours the window, as Settings hides the dark/light selector, and shown again
    /// when the preset gives way to the original's look at Interface and above.
    #[must_use]
    pub const fn shows_theme_modes(&self) -> bool {
        self.effective_theme_preset().is_default()
    }

    /// Which icon the item should be showing.
    #[must_use]
    pub const fn icon(&self) -> TrayIcon {
        TrayIcon::of(self.power, self.processing)
    }

    /// One of the tooltip's device lines: `"Output: <device>"` or `"Input: <device>"`, with `Off`
    /// for a lane that has none (`docs/spec/12-audio-io.md` §28).
    #[must_use]
    pub fn device_line(&self, direction: DeviceDirection) -> String {
        // `"Output: "` is the original's key, trailing space and all; `"Input: "` is CrossFX's.
        let key = match direction {
            DeviceDirection::Output => "Output: ",
            DeviceDirection::Input => "Input: ",
        };
        let device = match self.device(direction) {
            Some(device) => device.name.clone(),
            None => self
                .lane(direction)
                .unlisted
                .clone()
                .unwrap_or_else(|| tr("Off")),
        };
        format!("{}{device}", tr(key))
    }

    /// The two device lines, output first; the output's alone while the microphone is hidden.
    #[must_use]
    pub fn device_lines(&self) -> String {
        if self.microphone_hidden {
            return self.device_line(DeviceDirection::Output);
        }
        format!(
            "{}\n{}",
            self.device_line(DeviceDirection::Output),
            self.device_line(DeviceDirection::Input)
        )
    }

    /// The tooltip as the original's `setStatus` composes it (`FxSystemTrayView.cpp:78-84`):
    /// `"CrossFX is on."`, a blank line, then `"Output: "` and the device — and under it, for the
    /// lane the original never had, `"Input: "` and the microphone.
    ///
    /// The original builds this with `swprintf_s` over a *translated* format string, which makes a
    /// bad translation a memory-safety bug (`:79`); Rust's formatting cannot be induced to do that.
    #[must_use]
    pub fn tooltip(&self) -> String {
        let mut head = self.status_line();
        // What stands in the way of the processing, right under it (the driver design §4.6, §4.7).
        if let Some(trouble) = &self.trouble {
            head = format!("{head}\n{trouble}");
        }
        // The preset heard with the application whose rule is in force (item 3.6, design S §6).
        if let Some(rule_app) = &self.rule_app
            && let Some(preset) = self
                .output
                .selected_preset
                .and_then(|index| self.output.presets.get(index))
                .map(preset_label)
        {
            head = format!("{head}\n{preset} · {rule_app}");
        }
        match self.speed.line() {
            // The speed mode under the status line, while it is not Normal (design §3.3).
            Some(speed) => format!("{head}\n{speed}\n\n{}", self.device_lines()),
            None => format!("{head}\n\n{}", self.device_lines()),
        }
    }

    /// The badge the icon carries for the speed mode, if any ([`TraySpeed::badge`]).
    #[must_use]
    pub const fn badge(&self) -> Option<SpeedBadge> {
        self.speed.badge()
    }

    /// `CrossFX is %s.` with `on`/`off`: the original's status line (`FxSystemTrayView.cpp:76-79`),
    /// whose translations are read under CrossFX's key (`crossfx_core::i18n::RENAMED_ORIGINALS`).
    #[must_use]
    pub fn status_line(&self) -> String {
        tr_args(
            "CrossFX is %s.",
            &[&tr(if self.power { "on" } else { "off" })],
        )
    }
}

/// What the user asked for by clicking the tray.
///
/// One variant per binding in `FxSystemTrayView.cpp:244-287` and `:365-368`, plus
/// [`TrayCommand::ToggleWindow`] for the left click (`:446-455`), which is a *different* action
/// from the menu's Open (`:253-255`), and the two lanes' own: a preset by lane, and `Off`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayCommand {
    /// Left click, or Enter on the item: show the window if it is hidden, hide it if it is showing.
    ToggleWindow,
    /// Menu ▸ Open — always shows, never hides.
    Open,
    /// Menu ▸ Turn On / Turn Off, carrying the requested state (`setPowerState(!power)`, `:257-259`).
    SetPower(bool),
    /// A preset of one lane's submenu, by name (`setPreset(id - 101)`, `:244-247`): the name,
    /// not the row, so a list that changed since the menu was drawn cannot pick another preset.
    SelectPreset {
        direction: DeviceDirection,
        name: String,
    },
    /// A device of one lane's group (`setOutput(id - 201)`, `:365-368`), by its `node.name` and
    /// direction rather than by its row: the list can change between drawing the menu and the
    /// click being handled — a hotplug, a newcomer ranked first — and a row would then pick
    /// another device, perhaps of the other lane. A device no longer listed does nothing.
    SelectDevice {
        direction: DeviceDirection,
        node_name: String,
    },
    /// A lane's `Off` row: detach it.
    Detach(DeviceDirection),
    /// Menu ▸ Settings. The original's handler runs a modal loop here (`:261-265`); this one must
    /// return at once and let the GUI thread open the pane.
    OpenSettings,
    /// Menu ▸ Theme ▸ Dark | Light (`:267-273`).
    SetTheme(ThemeMode),
    /// Menu ▸ Speed mode ▸ a mode (item 3.10, design §5.2).
    SetSpeedMode(SpeedMode),
    /// Menu ▸ Speed mode ▸ a quick value of the mode the menu was drawn for, in hundredths
    /// ([`crossfx_ui::speed::hundredths`]): the mode, not the selected one at the click, so that a
    /// mode changed in between keeps its own rate.
    SetSpeedRate(SpeedMode, u32),
    /// Menu ▸ Speed mode ▸ Install the browser script…: the page that installs it, opened in the
    /// browser. Offered while no script has ever connected.
    InstallBrowserScript,
    /// Get VB-CABLE…, under the greyed microphones (Windows): VB-Audio's page, in the browser.
    GetVbCable,
    /// Menu ▸ Exit. The only way to quit from the UI in the original (`:285-287`).
    Exit,
}

/// The StatusNotifierItem itself.
///
/// Public because [`TrayHandle`] names it, and because the menu is worth testing without a D-Bus
/// session: build one and call [`Tray::menu`].
#[cfg(target_os = "linux")]
pub struct FxTray {
    state: TrayState,
    /// Rasterised once and kept here, not in the mirror the application replaces on each redraw.
    pixmaps: TrayPixmaps,
    tx: WakingSender<TrayCommand>,
    /// Whether a `StatusNotifierWatcher` is actually there to draw the icon.
    ///
    /// Shared with the GUI thread, which needs it to answer one question honestly: when the
    /// window hides, is there anything left on screen? On a GNOME session without the
    /// AppIndicator extension there is not — no window, no icon, and until now no message saying
    /// so, which leaves a running process the user cannot see or reach.
    ///
    /// ksni reports changes, not the state: a registration that succeeds calls nothing at all,
    /// and [`Tray::watcher_online`] comes only after a [`Tray::watcher_offline`]
    /// (`ksni-0.3.6/src/service.rs:82-100`, `:138-142`). So [`spawn`] sets it before registering
    /// ([`FxTray::expecting_a_watcher`]) and ksni's callbacks correct it from there: a watcher
    /// missing at the start is a `watcher_offline` inside the spawn itself, before it returns.
    /// Starting from `false` instead, as 0.4.0 did, took a tray that was already running for none.
    watcher: Arc<AtomicBool>,
}

#[cfg(target_os = "linux")]
impl FxTray {
    /// An item drawing `state`, sending what is clicked on `tx`, with no pixmaps: a panel then
    /// resolves the icon by name alone. [`FxTray::with_pixmaps`] adds them.
    #[must_use]
    pub fn new(state: TrayState, tx: impl Into<WakingSender<TrayCommand>>) -> Self {
        Self {
            state,
            pixmaps: TrayPixmaps::default(),
            tx: tx.into(),
            watcher: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Offer `pixmaps` beside the icon's name.
    #[must_use]
    pub fn with_pixmaps(self, pixmaps: TrayPixmaps) -> Self {
        Self { pixmaps, ..self }
    }

    /// Count the icon as shown until ksni says otherwise: what a successful registration looks
    /// like, since ksni calls nothing for one (see the `watcher` field). An item built by
    /// [`FxTray::new`] alone, which nothing registers, is not shown.
    #[must_use]
    pub fn expecting_a_watcher(self) -> Self {
        self.watcher.store(true, Ordering::Relaxed);
        self
    }

    /// The flag the GUI thread reads to find out whether the icon is really there.
    #[must_use]
    pub fn watcher_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.watcher)
    }

    /// The mirror the menu is built from.
    #[must_use]
    pub fn state(&self) -> &TrayState {
        &self.state
    }

    /// Callbacks only ever do this. A full channel means the application is not draining it, which
    /// is a bug in the application and not something the D-Bus task can wait out.
    fn send(&self, command: TrayCommand) {
        if self.tx.try_send(command).is_err() {
            log::warn!("dropped a tray command: the application is not reading them");
        }
    }

    /// The two lanes' preset submenus, `Output Presets ▸` and `Input Presets ▸` — the original's
    /// `Preset Select ▸`, once per lane. The original drops it while the power is off
    /// (`FxSystemTrayView.cpp:313-316`); here it stays, as the window's preset list and the
    /// command line do, so a preset can be picked before switching on (0.4.0 audit R7) — except
    /// at «Как в оригинальном FxSound LLC» = Interface and above, where both go with the power as
    /// there ([`WindowsLook::PresetsNeedPower`]). A lane with no presets has no submenu.
    fn preset_menus(&self) -> Vec<MenuItem<Self>> {
        if !self.state.power
            && self
                .state
                .windows_parity
                .windows_look(WindowsLook::PresetsNeedPower)
        {
            return Vec::new();
        }
        DeviceDirection::ALL
            .into_iter()
            .filter_map(|direction| self.preset_menu(direction))
            .collect()
    }

    fn preset_menu(&self, direction: DeviceDirection) -> Option<MenuItem<Self>> {
        let lane = self.state.lane(direction);
        if lane.presets.is_empty() {
            return None;
        }
        let mut submenu = Vec::new();
        if let Some(group) = self.preset_group(direction, true) {
            submenu.push(group);
        }
        // The separator the original inserts where `preset.type` changes (`:238-242`). It has to
        // sit *between* two radio groups because DBusMenu radio state is per group.
        if submenu.len() == 1 && lane.presets.iter().any(|preset| !preset.factory) {
            submenu.push(MenuItem::Separator);
        }
        if let Some(group) = self.preset_group(direction, false) {
            submenu.push(group);
        }
        Some(
            SubMenu {
                label: preset_menu_label(direction),
                submenu,
                ..Default::default()
            }
            .into(),
        )
    }

    fn preset_group(&self, direction: DeviceDirection, factory: bool) -> Option<MenuItem<Self>> {
        let lane = self.state.lane(direction);
        let indices: Vec<usize> = lane
            .presets
            .iter()
            .enumerate()
            .filter(|(_, preset)| preset.factory == factory)
            .map(|(i, _)| i)
            .collect();
        if indices.is_empty() {
            return None;
        }
        let options = indices
            .iter()
            .map(|&i| RadioItem {
                label: dbusmenu_text(&preset_label(&lane.presets[i])),
                ..Default::default()
            })
            .collect();
        // `usize::MAX` when the selection lives in the *other* group: ksni ticks the option whose
        // index equals `selected` (`ksni-0.3.6/src/menu.rs:947-948`), so an unreachable index
        // leaves the whole group unticked, which is what a split radio group needs.
        let selected = lane
            .selected_preset
            .and_then(|selected| indices.iter().position(|&i| i == selected))
            .unwrap_or(usize::MAX);
        let names: Vec<String> = indices
            .iter()
            .map(|&i| lane.presets[i].name.clone())
            .collect();
        Some(
            RadioGroup {
                selected,
                select: Box::new(move |tray: &mut Self, index| {
                    if let Some(name) = names.get(index) {
                        tray.send(TrayCommand::SelectPreset {
                            direction,
                            name: name.clone(),
                        });
                    }
                }),
                options,
            }
            .into(),
        )
    }

    /// The two lanes' device submenus, `Playback Device Select ▸` (`FxSystemTrayView.cpp:339-381`,
    /// always a submenu here) and `Recording Device Select ▸` (0.4.0 audit #32), each present only
    /// when its direction has devices. Radio state is per group in DBusMenu, so the two lanes'
    /// ticks are independent, as the lanes are.
    fn device_menus(&self) -> Vec<MenuItem<Self>> {
        DeviceDirection::ALL
            .into_iter()
            .filter_map(|direction| {
                let group = self.device_group(direction)?;
                Some(
                    SubMenu {
                        label: device_menu_label(direction),
                        submenu: vec![group],
                        ..Default::default()
                    }
                    .into(),
                )
            })
            .collect()
    }

    /// A device's row: cut after [`WINDOWS_LABEL_MAX`] characters as in the original for a playback
    /// device at «Как в оригинальном FxSound LLC» = Interface and above, in its middle past
    /// [`MENU_LABEL_MAX`] otherwise (0.4.0 audit #31).
    fn device_label(&self, direction: DeviceDirection, name: &str) -> String {
        device_row_label(&self.state, direction, name)
    }

    /// One lane's radio group — `Off`, then its direction's devices — or `None` when the direction
    /// has no devices.
    fn device_group(&self, direction: DeviceDirection) -> Option<MenuItem<Self>> {
        let indices: Vec<usize> = self
            .state
            .devices
            .iter()
            .enumerate()
            .filter(|(_, device)| device.direction == direction)
            .map(|(i, _)| i)
            .collect();
        if indices.is_empty() {
            return None;
        }
        let options = std::iter::once(RadioItem {
            label: tr("Off"),
            ..Default::default()
        })
        .chain(indices.iter().map(|&i| RadioItem {
            label: dbusmenu_text(&self.device_label(direction, &self.state.devices[i].name)),
            ..Default::default()
        }))
        .collect();
        // Row 0 is `Off`; a device index that no longer points into this direction's rows ticks
        // nothing rather than the wrong row.
        let lane = self.state.lane(direction);
        let selected = match lane.device {
            None if lane.unlisted.is_some() => usize::MAX,
            None => 0,
            Some(device) => indices
                .iter()
                .position(|&i| i == device)
                .map_or(usize::MAX, |row| row + 1),
        };
        Some(
            RadioGroup {
                selected,
                select: Box::new(move |tray: &mut Self, row| match row {
                    0 => tray.send(TrayCommand::Detach(direction)),
                    row => {
                        if let Some(device) = indices
                            .get(row - 1)
                            .and_then(|&device| tray.state.devices.get(device))
                        {
                            let node_name = device.node_name.clone();
                            tray.send(TrayCommand::SelectDevice {
                                direction,
                                node_name,
                            });
                        }
                    }
                }),
                options,
            }
            .into(),
        )
    }

    /// `Speed mode ▸ the four modes | the quick values` (item 3.10, design §5.2), as two radio
    /// groups around a separator ([`speed_rows`]), with the install row between them while no
    /// browser script has ever connected. None while the speed modes are hidden.
    fn speed_menu(&self) -> Option<MenuItem<Self>> {
        let rows = speed_rows(&self.state.speed);
        if rows.is_empty() {
            return None;
        }
        let mut submenu: Vec<MenuItem<Self>> = Vec::new();
        for group in rows.split(|row| *row == SpeedRow::Separator) {
            let mut options = Vec::new();
            let mut commands = Vec::new();
            let mut selected = 0;
            for row in group {
                match row {
                    SpeedRow::Check {
                        label,
                        checked,
                        command,
                    } => {
                        if *checked {
                            selected = options.len();
                        }
                        options.push(RadioItem {
                            label: label.clone(),
                            ..Default::default()
                        });
                        commands.push(command.clone());
                    }
                    SpeedRow::Greyed { label, command } => {
                        options.push(RadioItem {
                            label: label.clone(),
                            enabled: false,
                            ..Default::default()
                        });
                        commands.push(command.clone());
                    }
                    // A group of its own, after the modes.
                    SpeedRow::Install { label } => {
                        submenu.push(MenuItem::Separator);
                        submenu.push(
                            StandardItem {
                                label: label.clone(),
                                activate: Box::new(|tray: &mut Self| {
                                    tray.send(TrayCommand::InstallBrowserScript);
                                }),
                                ..Default::default()
                            }
                            .into(),
                        );
                    }
                    SpeedRow::Separator => {}
                }
            }
            if options.is_empty() {
                continue;
            }
            if !submenu.is_empty() {
                submenu.push(MenuItem::Separator);
            }
            submenu.push(
                RadioGroup {
                    selected,
                    select: Box::new(move |tray: &mut Self, index| {
                        if let Some(command) = commands.get(index) {
                            tray.send(command.clone());
                        }
                    }),
                    options,
                }
                .into(),
            );
        }
        Some(
            SubMenu {
                label: speed_menu_label(),
                submenu,
                ..Default::default()
            }
            .into(),
        )
    }

    /// `Theme ▸ Dark | Light` (`FxSystemTrayView.cpp:289-290`, `:319`), hidden while a custom
    /// theme preset colours the window (as Settings hides the dark/light selector there). Ticks
    /// the effective mode, so the tick always matches the palette the window is drawn in.
    fn theme_menu(&self) -> Option<MenuItem<Self>> {
        if !self.state.shows_theme_modes() {
            return None;
        }
        // `FxThemeMode { Dark = 0, Light }` (`FxTheme.h:28`); keep that order so the radio index
        // and the enum agree.
        let modes = [ThemeMode::Dark, ThemeMode::Light];
        let selected = modes
            .iter()
            .position(|&mode| mode == self.state.effective_theme_mode())
            .unwrap_or(0);
        Some(
            SubMenu {
                label: tr("Theme"),
                submenu: vec![
                    RadioGroup {
                        selected,
                        select: Box::new(move |tray: &mut Self, index| {
                            if let Some(&mode) = modes.get(index) {
                                tray.send(TrayCommand::SetTheme(mode));
                            }
                        }),
                        options: vec![
                            RadioItem {
                                label: tr("Dark"),
                                ..Default::default()
                            },
                            RadioItem {
                                label: tr("Light"),
                                ..Default::default()
                            },
                        ],
                    }
                    .into(),
                ],
                ..Default::default()
            }
            .into(),
        )
    }
}

#[cfg(target_os = "linux")]
impl Tray for FxTray {
    /// A left click activates rather than popping the menu, matching `NIN_SELECT`
    /// (`FxSystemTrayView.cpp:446-455`).
    const MENU_ON_ACTIVATE: bool = false;

    fn id(&self) -> String {
        APP_ID.to_owned()
    }

    fn title(&self) -> String {
        crossfx_core::identity::PRODUCT.to_owned()
    }

    /// The item represents the application, not a piece of hardware, which is what
    /// `ApplicationStatus` means in the SNI spec (`ksni-0.3.6/src/tray.rs:24-41`).
    fn category(&self) -> Category {
        Category::ApplicationStatus
    }

    /// Always visible — see departure 2 in the module docs.
    fn status(&self) -> Status {
        Status::Active
    }

    /// No name while the icon carries the speed badge: a host that has a name draws the themed icon
    /// and never the pixmap, and the themed icons have no badge (design §5.2).
    fn icon_name(&self) -> String {
        if self.state.badge().is_some() {
            return String::new();
        }
        self.state.icon().name().to_owned()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        self.pixmaps
            .for_badged(self.state.icon(), self.state.badge())
            .to_vec()
    }

    /// Many panels render only the tooltip's `title`, so the line that changes with the power goes
    /// there and the two lanes' devices follow in the description, a line each
    /// (`docs/spec/07-startup-tray.md` §5.8).
    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            icon_name: self.icon_name(),
            icon_pixmap: Vec::new(),
            title: self.state.status_line(),
            // The speed mode first, while it is not Normal (design §3.3).
            description: match self.state.speed.line() {
                Some(speed) => format!("{speed}\n{}", self.state.device_lines()),
                None => self.state.device_lines(),
            },
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(TrayCommand::ToggleWindow);
    }

    /// The original binds neither a middle click nor a double click
    /// (`FxSystemTrayView.cpp:434-478`), and inventing one here would be a behaviour no user of the
    /// original expects.
    fn secondary_activate(&mut self, _x: i32, _y: i32) {}

    fn scroll(&mut self, _delta: i32, _orientation: ksni::Orientation) {}

    /// The tree of `showContextMenu` (`FxSystemTrayView.cpp:216-330`), in its order.
    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut menu: Vec<MenuItem<Self>> = vec![
            StandardItem {
                label: tr("Open"),
                activate: Box::new(|tray: &mut Self| tray.send(TrayCommand::Open)),
                ..Default::default()
            }
            .into(),
            StandardItem {
                // `power ? "Turn Off" : "Turn On"` (`:300-303`). The original greys it out in a
                // remote session (`:302`); Linux has no such lock
                // (`docs/spec/05-controller-model.md` §18.6), so it is always usable.
                label: if self.state.power {
                    tr("Turn Off")
                } else {
                    tr("Turn On")
                },
                activate: Box::new(|tray: &mut Self| {
                    tray.send(TrayCommand::SetPower(!tray.state.power));
                }),
                ..Default::default()
            }
            .into(),
        ];

        menu.extend(self.preset_menus());
        menu.extend(self.speed_menu());
        let devices = self.device_menus();
        if !devices.is_empty() {
            // The separator that wraps the device section in the original (`:344-347`, `:380`).
            menu.push(MenuItem::Separator);
            menu.extend(devices);
            menu.push(MenuItem::Separator);
        }

        menu.push(
            StandardItem {
                label: tr("Settings"),
                activate: Box::new(|tray: &mut Self| tray.send(TrayCommand::OpenSettings)),
                ..Default::default()
            }
            .into(),
        );
        if let Some(theme) = self.theme_menu() {
            menu.push(theme);
        }
        // No Always On Top here: departure 5 in the module docs.
        menu.push(
            StandardItem {
                label: tr("Exit"),
                icon_name: "application-exit".to_owned(),
                activate: Box::new(|tray: &mut Self| tray.send(TrayCommand::Exit)),
                ..Default::default()
            }
            .into(),
        );
        menu
    }

    /// The `StatusNotifierWatcher` went away — a panel restarting, or a session that has not
    /// started one yet. Returning `true` keeps the service alive and waiting, which is the
    /// analogue of re-adding the icon on the `"TaskbarCreated"` broadcast
    /// (`FxSystemTrayView.cpp:42`, `:438-441`). Returning `false` would shut it down for good.
    fn watcher_offline(&self, reason: ksni::OfflineReason) -> bool {
        log::warn!("no StatusNotifierWatcher: {reason:?}; waiting for one to appear");
        self.watcher.store(false, Ordering::Relaxed);
        true
    }

    /// A watcher appeared — a panel starting, or the session finally providing one. ksni calls it
    /// only when the watcher's name had no owner before, which is after a `watcher_offline`.
    fn watcher_online(&self) {
        log::info!("a StatusNotifierWatcher is present; the tray icon is visible");
        self.watcher.store(true, Ordering::Relaxed);
    }
}

/// The GUI thread's end of the tray.
///
/// [`Handle::update`] here is the *blocking* one (`ksni-0.3.6/src/blocking.rs:205`), so the egui
/// thread can call it directly without an async runtime of its own.
#[cfg(target_os = "linux")]
pub struct TrayHandle {
    handle: Handle<FxTray>,
    watcher: Arc<AtomicBool>,
}

#[cfg(target_os = "linux")]
impl TrayHandle {
    /// Whether the icon is actually on screen.
    ///
    /// `spawn` succeeds on a session with no `StatusNotifierWatcher` — deliberately, so the icon
    /// appears the moment a panel starts — which means "the tray is running" and "the tray is
    /// visible" are two different questions. This answers the second.
    #[must_use]
    pub fn is_visible(&self) -> bool {
        self.watcher.load(Ordering::Relaxed)
    }

    /// Push a change into the tray and let ksni emit the D-Bus property signals.
    ///
    /// Returns `false` when the service is gone — mutating a `TrayState` anywhere else does
    /// nothing at all, because this call is what makes a change visible.
    pub fn update(&self, f: impl FnOnce(&mut TrayState)) -> bool {
        self.handle
            .update(|tray: &mut FxTray| f(&mut tray.state))
            .is_some()
    }

    /// `FxSystemTrayView::setStatus(power, processing)` (`FxSystemTrayView.cpp:66-121`): the icon
    /// and the tooltip in one call, which is how every caller in the C++ uses it.
    pub fn set_status(&self, power: bool, processing: bool) -> bool {
        self.update(|state| {
            state.power = power;
            state.processing = processing;
        })
    }

    /// `true` once the service has shut down.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }

    /// Remove the item, the analogue of `Shell_NotifyIcon(NIM_DELETE)` (`:56-59`). Returns once
    /// the service is really gone, so it is safe to call on the way out of `main`.
    pub fn shutdown(&self) {
        self.handle.shutdown().wait();
    }
}

/// The tray is redrawn from the controller's events (`crate::events::fan_out`): the whole mirror
/// at once, and only when something it draws changed — every update is a D-Bus round trip and a
/// set of property signals.
#[cfg(target_os = "linux")]
impl crate::events::TraySink for TrayHandle {
    fn redraw(&self, state: TrayState) {
        self.update(|mirror| *mirror = state);
    }
}

/// Register the tray item and start serving it, with the icons rasterised for hosts that do not
/// look them up by name.
///
/// `assume_sni_available(true)` turns "no watcher yet" into a [`Tray::watcher_offline`] callback
/// instead of a hard error (`ksni-0.3.6/src/lib.rs:480-493`), because a session-start app routinely
/// beats its panel to the bus. The cost is that a desktop with *no* SNI host at all — GNOME
/// without the AppIndicator extension — never reports an error, so the caller should also warn the
/// user when nothing has registered after a few seconds; with the window hidden and no tray the
/// app is otherwise invisible (`docs/spec/07-startup-tray.md` §5.8).
///
/// The icon counts as shown from the start ([`FxTray::expecting_a_watcher`]): a watcher that is
/// already there takes the item without any callback, and one that is not is reported through
/// `watcher_offline` before this returns, so [`TrayHandle::is_visible`] is right from the first
/// call.
///
/// # Errors
///
/// If the session bus is unreachable or the item cannot be registered.
#[cfg(target_os = "linux")]
pub fn spawn(
    state: TrayState,
    tx: impl Into<WakingSender<TrayCommand>>,
) -> Result<TrayHandle, ksni::Error> {
    let tray = FxTray::new(state, tx)
        .with_pixmaps(TrayPixmaps::rasterised())
        .expecting_a_watcher();
    let watcher = tray.watcher_flag();
    let handle = tray.assume_sni_available(true).spawn()?;
    Ok(TrayHandle { handle, watcher })
}

/// A device's row in `state`'s tray: cut after [`WINDOWS_LABEL_MAX`] characters as in the original
/// for a playback device at «Как в оригинальном FxSound LLC» = Interface and above, in its middle
/// past [`MENU_LABEL_MAX`] otherwise (0.4.0 audit #31). The one rule for both systems' trays.
pub(crate) fn device_row_label(
    state: &TrayState,
    direction: DeviceDirection,
    name: &str,
) -> String {
    if direction == DeviceDirection::Output
        && state.windows_parity.windows_look(WindowsLook::TrayNames)
    {
        truncate_label_as_windows(name)
    } else {
        truncate_label(name)
    }
}

/// A lane's preset submenu, by its direction.
pub(crate) fn preset_menu_label(direction: DeviceDirection) -> String {
    match direction {
        DeviceDirection::Output => tr("Output Presets"),
        DeviceDirection::Input => tr("Input Presets"),
    }
}

/// A lane's device submenu, by its direction: the original's playback item, and its twin for the
/// microphones.
pub(crate) fn device_menu_label(direction: DeviceDirection) -> String {
    match direction {
        DeviceDirection::Output => tr("Playback Device Select"),
        DeviceDirection::Input => tr("Recording Device Select"),
    }
}

/// `"<name> *"` for a preset with unsaved changes (`FxSystemTrayView.cpp:231`).
pub(crate) fn preset_label(preset: &TrayPreset) -> String {
    if preset.modified {
        format!("{} *", preset.name)
    } else {
        preset.name.clone()
    }
}

/// A device name as its row shows it: whole up to [`MENU_LABEL_MAX`] characters, and beyond that
/// its first and last characters around a `…`, [`MENU_LABEL_MAX`] in all — so the start that
/// names the card and the end that names the profile or the port both stay (0.4.0 audit #31). The
/// original's `getTruncatedText(text, 30)` (`FxSystemTrayView.cpp:422-432`) kept the first 27 and
/// `"..."`.
fn truncate_label(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= MENU_LABEL_MAX {
        return text.to_owned();
    }
    let kept = MENU_LABEL_MAX - 1;
    let head: String = chars[..kept / 2].iter().collect();
    let tail: String = chars[chars.len() - (kept - kept / 2)..].iter().collect();
    format!("{}…{}", head.trim_end(), tail.trim_start())
}

/// A playback device's name as the original's tray shows it: whole up to
/// [`WINDOWS_LABEL_MAX`] characters, and beyond that its first `WINDOWS_LABEL_MAX - 3` and `...`
/// (`FxSystemTrayView::getTruncatedText`, `FxSystemTrayView.cpp:422-432`).
fn truncate_label_as_windows(text: &str) -> String {
    const ELLIPSIS: &str = "...";
    if text.chars().count() <= WINDOWS_LABEL_MAX {
        return text.to_owned();
    }
    let head: String = text
        .chars()
        .take(WINDOWS_LABEL_MAX - ELLIPSIS.len())
        .collect();
    format!("{head}{ELLIPSIS}")
}

/// A name as a DBusMenu label shows it. There an underscore is no letter: `__` shows as one,
/// every other is hidden and the first of them marks the next letter as the row's access key
/// (`ksni-0.3.8/src/menu/helper.rs:32-38`), so a preset called "Bass_Boost_2" would read
/// "BassBoost2" with its `B` underlined. Doubling each makes the name come out as it is, as
/// `crate::win::tray`'s `menu_text` does for the `&` of a Win32 menu. Applied to what the user
/// names (presets, devices), after the cut, so the length counted is the one shown.
#[cfg(target_os = "linux")]
fn dbusmenu_text(label: &str) -> String {
    label.replace('_', "__")
}

// The StatusNotifierItem's: `crate::win::tray` has the Windows tray's own.
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crossbeam_channel::{Receiver, unbounded};

    const OUT: DeviceDirection = DeviceDirection::Output;
    const IN: DeviceDirection = DeviceDirection::Input;

    fn preset(name: &str, factory: bool, modified: bool) -> TrayPreset {
        TrayPreset {
            name: name.to_owned(),
            factory,
            modified,
        }
    }

    fn device(name: &str, direction: DeviceDirection) -> TrayDevice {
        TrayDevice {
            name: name.to_owned(),
            node_name: node_name(name),
            direction,
        }
    }

    /// The `node.name` [`device`] gives a device called `name`.
    fn node_name(name: &str) -> String {
        format!("node.{}", name.to_lowercase().replace(' ', "_"))
    }

    /// What picking the device called `name` sends.
    fn pick(name: &str, direction: DeviceDirection) -> TrayCommand {
        TrayCommand::SelectDevice {
            direction,
            node_name: node_name(name),
        }
    }

    /// Three outputs — one of them a mono headset, selectable like any other — and the two
    /// capture devices of the development machine, the speakers on the first output and the
    /// microphone lane off.
    fn populated() -> TrayState {
        TrayState {
            output: TrayLane {
                presets: vec![
                    preset("General", true, false),
                    preset("Bass Booster", true, false),
                    preset("My Mix", false, true),
                ],
                selected_preset: Some(2),
                device: Some(0),
                unlisted: None,
            },
            input: TrayLane {
                presets: vec![
                    preset("Podcast", true, false),
                    preset("Streaming", true, false),
                ],
                selected_preset: Some(0),
                device: None,
                unlisted: None,
            },
            devices: vec![
                device("Built-in Audio Analogue Stereo", OUT),
                device("HDMI / DisplayPort 3 Output That Goes On Forever", OUT),
                device("Mono Headset", OUT),
                device("fifine Microphone Analogue Stereo", IN),
                device("Ryzen HD Audio Controller Analogue Stereo", IN),
            ],
            ..TrayState::default()
        }
    }

    /// `populated()` with the microphone lane on the fifine.
    fn both_lanes() -> TrayState {
        let mut state = populated();
        state.input.device = Some(3);
        state
    }

    fn with_state(state: TrayState) -> (FxTray, Receiver<TrayCommand>) {
        let (tx, rx) = unbounded();
        (FxTray::new(state, tx), rx)
    }

    fn label(item: &MenuItem<FxTray>) -> String {
        match item {
            MenuItem::Standard(item) => item.label.clone(),
            MenuItem::Checkmark(item) => item.label.clone(),
            MenuItem::SubMenu(item) => item.label.clone(),
            MenuItem::Separator => "---".to_owned(),
            MenuItem::RadioGroup(_) => "<radio>".to_owned(),
        }
    }

    fn labels(menu: &[MenuItem<FxTray>]) -> Vec<String> {
        menu.iter().map(label).collect()
    }

    fn submenu_of<'a>(menu: &'a [MenuItem<FxTray>], name: &str) -> &'a [MenuItem<FxTray>] {
        menu.iter()
            .find_map(|item| match item {
                MenuItem::SubMenu(sub) if sub.label == name => Some(sub.submenu.as_slice()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no `{name}` submenu in {:?}", labels(menu)))
    }

    fn radio_groups(menu: &[MenuItem<FxTray>]) -> Vec<&RadioGroup<FxTray>> {
        menu.iter()
            .filter_map(|item| match item {
                MenuItem::RadioGroup(group) => Some(group),
                _ => None,
            })
            .collect()
    }

    fn options(group: &RadioGroup<FxTray>) -> Vec<String> {
        group.options.iter().map(|o| o.label.clone()).collect()
    }

    fn activate(menu: &[MenuItem<FxTray>], name: &str, tray: &mut FxTray) {
        let item = menu
            .iter()
            .find(|item| label(item) == name)
            .unwrap_or_else(|| panic!("no `{name}` item in {:?}", labels(menu)));
        match item {
            MenuItem::Standard(item) => (item.activate)(tray),
            MenuItem::Checkmark(item) => (item.activate)(tray),
            other => panic!("`{}` is not clickable", label(other)),
        }
    }

    #[test]
    fn the_menu_carries_the_windows_items_in_the_windows_order_with_a_preset_submenu_per_lane() {
        let (tray, _rx) = with_state(populated());
        assert_eq!(
            labels(&tray.menu()),
            vec![
                "Open",
                "Turn Off",
                "Output Presets",
                "Input Presets",
                "Speed mode",
                "---",
                "Playback Device Select",
                "Recording Device Select",
                "---",
                "Settings",
                "Theme",
                "Exit",
            ]
        );
    }

    #[test]
    fn the_menu_has_no_always_on_top_item_that_would_change_nothing() {
        // Departure 5: winit's Wayland backend ignores window levels, so the item is gone rather
        // than ticked for nothing, whether the power is on or off.
        for power in [true, false] {
            let (tray, _rx) = with_state(TrayState {
                power,
                ..populated()
            });
            let labels = labels(&tray.menu());
            assert!(
                !labels
                    .iter()
                    .any(|label| label == "Always On Top" || *label == tr("Always On Top")),
                "{labels:?}"
            );
        }
    }

    #[test]
    fn the_preset_submenus_stay_while_the_power_is_off() {
        // `FxSystemTrayView.cpp:313-316` drops them with the power off; CrossFX keeps them, as
        // the window's list and the command line do (0.4.0 audit R7).
        let (on, _rx) = with_state(populated());
        let (tray, _rx) = with_state(TrayState {
            power: false,
            ..populated()
        });
        let off = labels(&tray.menu());
        assert!(off.contains(&tr("Output Presets")), "{off:?}");
        assert!(off.contains(&tr("Input Presets")), "{off:?}");
        assert_eq!(off[1], "Turn On", "the item says what it will do");
        assert!(off.contains(&tr("Playback Device Select")));
        assert!(off.contains(&tr("Recording Device Select")));
        // The same items as with the power on, but for the power item's words.
        let on = labels(&on.menu());
        assert_eq!(off.len(), on.len(), "{off:?} / {on:?}");
    }

    #[test]
    fn at_interface_the_preset_submenus_go_with_the_power_as_on_windows() {
        // `FxSystemTrayView.cpp:313-316`, at «Как в оригинальном FxSound LLC» = Interface (R7 set
        // back).
        for level in [WindowsParity::Interface, WindowsParity::Sound] {
            let (on, _rx) = with_state(TrayState {
                windows_parity: level,
                ..populated()
            });
            let (off, _rx) = with_state(TrayState {
                power: false,
                windows_parity: level,
                ..populated()
            });
            let on = labels(&on.menu());
            let off = labels(&off.menu());
            assert!(on.contains(&tr("Output Presets")), "{on:?}");
            assert!(!off.contains(&tr("Output Presets")), "{off:?}");
            assert!(!off.contains(&tr("Input Presets")), "{off:?}");
            assert_eq!(off[1], "Turn On", "the item says what it will do");
            assert!(off.contains(&tr("Playback Device Select")));
        }
    }

    #[test]
    fn the_speed_submenu_is_two_radio_groups_and_the_badge_is_the_pixmap_without_a_name() {
        let speed = TraySpeed {
            hidden: false,
            mode: SpeedMode::Slowed,
            rate: Some(83),
            wide: false,
            effective: SpeedMode::Slowed,
            remember: true,
            script_missing: false,
        };
        let (mut tray, rx) = with_state(TrayState {
            speed,
            ..populated()
        });
        tray.pixmaps = TrayPixmaps::rasterised();
        let menu = tray.menu();
        let submenu = submenu_of(&menu, "Speed mode");
        assert_eq!(labels(submenu), ["<radio>", "---", "<radio>"]);
        let groups = radio_groups(submenu);
        assert_eq!(
            options(groups[0]),
            ["Normal", "Slowed", "Speed", "Slowed + Reverb"]
        );
        assert_eq!(groups[0].selected, 1);
        assert_eq!(
            options(groups[1]),
            ["0.75×", "0.80×", "0.83×", "0.85×", "0.90×"]
        );
        assert_eq!(groups[1].selected, 2);
        (groups[1].select)(&mut tray, 0);
        (groups[0].select)(&mut tray, 2);
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            [
                TrayCommand::SetSpeedRate(SpeedMode::Slowed, 75),
                TrayCommand::SetSpeedMode(SpeedMode::Speed)
            ]
        );
        // Badged: no icon name, so that the host draws the pixmap, which differs from the plain
        // one only in its corner (the shared drawing's test checks the corner).
        assert_eq!(tray.icon_name(), "");
        let badged = tray.icon_pixmap();
        assert_eq!(badged.len(), PIXMAP_SIZES.len());
        let plain = tray.pixmaps.for_icon(tray.state.icon()).to_vec();
        assert_eq!(plain.len(), badged.len());
        for (plain, badged) in plain.iter().zip(&badged) {
            assert_eq!((plain.width, plain.height), (badged.width, badged.height));
            assert_ne!(plain.data, badged.data);
        }
        assert!(
            tray.tool_tip()
                .description
                .starts_with("Speed mode: Slowed, 0.83×\n")
        );
        // Normal: the themed icon by its name again, and no submenu rates.
        tray.state.speed.mode = SpeedMode::Original;
        tray.state.speed.effective = SpeedMode::Original;
        assert_eq!(tray.icon_name(), tray.state.icon().name());
        let data = |icons: &[Icon]| {
            icons
                .iter()
                .map(|icon| icon.data.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(data(&tray.icon_pixmap()), data(&plain));
        let menu = tray.menu();
        assert_eq!(labels(submenu_of(&menu, "Speed mode")), ["<radio>"]);
        // No script ever connected: the modes that need one disabled, and the way to install it.
        tray.state.speed.script_missing = true;
        let menu = tray.menu();
        let submenu = submenu_of(&menu, "Speed mode");
        assert_eq!(
            labels(submenu),
            ["<radio>", "---", "Install the browser script…"]
        );
        let enabled: Vec<bool> = radio_groups(submenu)[0]
            .options
            .iter()
            .map(|option| option.enabled)
            .collect();
        assert_eq!(enabled, [true, false, false, false]);
        activate(submenu, "Install the browser script…", &mut tray);
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            [TrayCommand::InstallBrowserScript]
        );
        // Hidden: no submenu at all.
        tray.state.speed.hidden = true;
        assert!(!labels(&tray.menu()).contains(&"Speed mode".to_owned()));
    }

    #[test]
    fn a_lane_with_no_presets_has_no_submenu() {
        let mut state = populated();
        state.input = TrayLane::default();
        let (tray, _rx) = with_state(state);
        let labels = labels(&tray.menu());
        assert!(labels.contains(&tr("Output Presets")), "{labels:?}");
        assert!(!labels.contains(&tr("Input Presets")), "{labels:?}");
    }

    #[test]
    fn the_power_item_is_always_usable_as_linux_has_no_remote_session_lock() {
        // The original greys it out in a remote session (`FxSystemTrayView.cpp:302`); the field
        // that carried that hook here never did anything (0.4.0 audit #36).
        for power in [true, false] {
            let (tray, _rx) = with_state(TrayState {
                power,
                ..populated()
            });
            let menu = tray.menu();
            let MenuItem::Standard(item) = &menu[1] else {
                panic!("the second item is Turn On/Off");
            };
            assert!(item.enabled);
        }
    }

    #[test]
    fn built_in_and_user_presets_are_separated_and_only_the_selection_is_ticked() {
        let (tray, _rx) = with_state(populated());
        let menu = tray.menu();
        let presets = submenu_of(&menu, "Output Presets");

        assert_eq!(
            labels(presets),
            vec!["<radio>", "---", "<radio>"],
            "a separator sits where the preset type changes"
        );

        let groups = radio_groups(presets);
        let built_in = &groups[0];
        let user = &groups[1];
        assert_eq!(options(built_in), vec!["General", "Bass Booster"]);
        assert_eq!(
            options(user),
            vec!["My Mix *"],
            "an unsaved preset gets a trailing star"
        );
        assert_eq!(user.selected, 0, "the selection is in the user group");
        assert!(
            built_in.selected >= built_in.options.len(),
            "no built-in preset may be ticked at the same time"
        );
    }

    #[test]
    fn each_lane_s_submenu_lists_its_own_presets_with_its_own_tick() {
        let (tray, _rx) = with_state(populated());
        let menu = tray.menu();
        let voices = submenu_of(&menu, "Input Presets");
        assert_eq!(
            labels(voices),
            vec!["<radio>"],
            "factory voices only: no separator"
        );
        let group = radio_groups(voices)[0];
        assert_eq!(options(group), vec!["Podcast", "Streaming"]);
        assert_eq!(group.selected, 0);
    }

    #[test]
    fn picking_a_preset_names_it_and_its_lane() {
        let (mut tray, rx) = with_state(populated());
        let menu = tray.menu();
        let music = radio_groups(submenu_of(&menu, "Output Presets"));
        (music[1].select)(&mut tray, 0);
        assert_eq!(
            rx.try_recv(),
            Ok(TrayCommand::SelectPreset {
                direction: OUT,
                name: "My Mix".to_owned(),
            }),
            "the name, without the unsaved-changes star"
        );
        let voices = radio_groups(submenu_of(&menu, "Input Presets"));
        (voices[0].select)(&mut tray, 1);
        assert_eq!(
            rx.try_recv(),
            Ok(TrayCommand::SelectPreset {
                direction: IN,
                name: "Streaming".to_owned(),
            })
        );
        (voices[0].select)(&mut tray, 9);
        assert!(rx.try_recv().is_err(), "a row past the group sends nothing");
    }

    /// What a DBusMenu host makes of a label: the text it shows and the access key it takes
    /// (`ksni-0.3.8/src/menu/helper.rs:32-38`). `__` shows as one underscore, any other is
    /// hidden, and the first of those marks the letter after it, unless it ends the label.
    fn as_a_host_shows(label: &str) -> (String, Option<char>) {
        let mut shown = String::new();
        let mut key = None;
        let mut chars = label.chars().peekable();
        while let Some(c) = chars.next() {
            if c != '_' {
                shown.push(c);
            } else if chars.peek() == Some(&'_') {
                chars.next();
                shown.push('_');
            } else if key.is_none() {
                key = chars.peek().copied();
            }
        }
        (shown, key)
    }

    #[test]
    fn a_host_makes_nothing_of_a_name_that_dbusmenu_text_has_doubled() {
        for name in [
            "Plain",
            "Bass_Boost_2",
            "_leading",
            "trailing_",
            "two__together",
            "___",
        ] {
            assert_eq!(
                as_a_host_shows(&dbusmenu_text(name)),
                (name.to_owned(), None),
                "{name}"
            );
        }
        assert_eq!(dbusmenu_text("Bass_Boost_2"), "Bass__Boost__2");
        assert_eq!(dbusmenu_text("Plain"), "Plain");
        // The host's reading of a label as it came, which is what this fixed: the underscores
        // vanish and the letter after the first becomes its access key.
        assert_eq!(
            as_a_host_shows("Bass_Boost_2"),
            ("BassBoost2".to_owned(), Some('B'))
        );
    }

    #[test]
    fn an_underscore_in_a_preset_or_a_device_name_is_shown_and_not_taken_for_an_access_key() {
        let mut state = populated();
        state
            .output
            .presets
            .push(preset("Bass_Boost_2", false, true));
        state.output.selected_preset = Some(3);
        state.devices.push(device("USB_Audio__Device_", OUT));
        let (mut tray, rx) = with_state(state);
        let menu = tray.menu();

        let presets = radio_groups(submenu_of(&menu, "Output Presets"));
        let user = options(presets[1]);
        assert_eq!(user, vec!["My Mix *", "Bass__Boost__2 *"]);
        assert_eq!(
            as_a_host_shows(&user[1]),
            ("Bass_Boost_2 *".to_owned(), None),
            "the host shows the name as it was saved"
        );
        (presets[1].select)(&mut tray, 1);
        assert_eq!(
            rx.try_recv(),
            Ok(TrayCommand::SelectPreset {
                direction: OUT,
                name: "Bass_Boost_2".to_owned(),
            }),
            "what is sent is the name itself, not its label"
        );

        let outputs = devices_of(&menu, OUT);
        let rows = options(outputs);
        assert_eq!(rows.len(), 5, "Off and four outputs");
        assert_eq!(rows[4], "USB__Audio____Device__");
        assert_eq!(
            as_a_host_shows(&rows[4]),
            ("USB_Audio__Device_".to_owned(), None)
        );
        for row in &rows[..4] {
            assert_eq!(row, &dbusmenu_text(row), "a name without one is left alone");
        }
        (outputs.select)(&mut tray, 4);
        assert_eq!(
            rx.try_recv(),
            Ok(pick("USB_Audio__Device_", OUT)),
            "the device is picked by its node name, not its label"
        );
    }

    #[test]
    fn a_long_device_name_with_underscores_is_cut_first_and_doubled_after() {
        let name = "Card_One_".repeat(9);
        assert!(name.chars().count() > MENU_LABEL_MAX);
        let mut state = populated();
        state.devices[2] = device(&name, OUT);
        let (tray, _rx) = with_state(state);
        let menu = tray.menu();
        let rows = options(devices_of(&menu, OUT));
        let (shown, key) = as_a_host_shows(&rows[3]);
        assert_eq!(shown, truncate_label(&name), "the cut is the one of a name");
        assert_eq!(shown.chars().count(), MENU_LABEL_MAX);
        assert_eq!(key, None);
    }

    #[test]
    fn a_preset_picked_in_the_tray_with_the_power_off_is_sent_as_with_it_on() {
        // 0.4.0 audit R7.
        let (mut tray, rx) = with_state(TrayState {
            power: false,
            ..populated()
        });
        let menu = tray.menu();
        let music = radio_groups(submenu_of(&menu, "Output Presets"));
        (music[1].select)(&mut tray, 0);
        assert_eq!(
            rx.try_recv(),
            Ok(TrayCommand::SelectPreset {
                direction: OUT,
                name: "My Mix".to_owned(),
            })
        );
    }

    /// The one radio group of a lane's device submenu.
    fn devices_of(menu: &[MenuItem<FxTray>], direction: DeviceDirection) -> &RadioGroup<FxTray> {
        let submenu = submenu_of(menu, &device_menu_label(direction));
        assert_eq!(
            labels(submenu),
            vec!["<radio>"],
            "one group and nothing else"
        );
        radio_groups(submenu)[0]
    }

    #[test]
    fn each_lane_has_a_device_submenu_of_its_own_that_starts_with_off() {
        // 0.4.0 audit #32: the microphones were listed under "Playback Device Select".
        let (tray, _rx) = with_state(both_lanes());
        let menu = tray.menu();
        let (outputs, inputs) = (devices_of(&menu, OUT), devices_of(&menu, IN));
        assert_eq!(
            options(outputs),
            vec![
                "Off",
                "Built-in Audio Analogue Stereo",
                "HDMI / DisplayPort 3 Output That Goes On Forever",
                "Mono Headset",
            ]
        );
        assert_eq!(
            options(inputs),
            vec![
                "Off",
                "fifine Microphone Analogue Stereo",
                "Ryzen HD Audio Controller Analogue Stereo",
            ],
            "whole, being shorter than the limit"
        );
        assert_eq!(outputs.selected, 1, "the speakers");
        assert_eq!(inputs.selected, 1, "and, beside them, the microphone");
        assert!(
            outputs.options.iter().all(|row| row.enabled),
            "a mono output is a valid target (U7), and Off always is"
        );
    }

    #[test]
    fn the_recording_submenu_is_translated_in_every_language() {
        for language in &crossfx_core::i18n::LANGUAGES[1..] {
            let table = crossfx_core::i18n::Catalogue::for_language(language);
            for key in ["Playback Device Select", "Recording Device Select"] {
                assert!(
                    table.get(key).is_some_and(|v| !v.is_empty()),
                    "{}: {key}",
                    language.code
                );
            }
        }
    }

    #[test]
    fn a_lane_that_is_off_ticks_its_off_row() {
        let (tray, _rx) = with_state(populated());
        let menu = tray.menu();
        assert_eq!(devices_of(&menu, OUT).selected, 1);
        assert_eq!(
            devices_of(&menu, IN).selected,
            0,
            "the microphone lane is off"
        );

        let mut state = populated();
        state.output.device = None;
        let (tray, _rx) = with_state(state);
        let menu = tray.menu();
        assert_eq!(
            devices_of(&menu, OUT).selected,
            0,
            "and so, now, is the speakers' lane"
        );
    }

    #[test]
    fn a_lane_on_a_device_the_list_does_not_carry_is_named_and_not_called_off() {
        let mut state = populated();
        state.output.device = None;
        state.output.unlisted = Some("WH-1000XM4".to_owned());
        assert_eq!(
            state.device_line(OUT),
            format!("{}WH-1000XM4", tr("Output: "))
        );
        let (tray, _rx) = with_state(state);
        let menu = tray.menu();
        let outputs = devices_of(&menu, OUT);
        assert!(
            outputs.selected >= outputs.options.len(),
            "neither Off nor another device is ticked"
        );
    }

    #[test]
    fn a_device_index_that_points_into_the_other_direction_ticks_nothing() {
        let mut state = populated();
        state.output.device = Some(3);
        let (tray, _rx) = with_state(state);
        let menu = tray.menu();
        let outputs = devices_of(&menu, OUT);
        assert!(outputs.selected >= outputs.options.len());
    }

    #[test]
    fn picking_a_device_reports_its_node_name_and_lane_and_off_detaches_the_lane() {
        let (mut tray, rx) = with_state(both_lanes());
        let menu = tray.menu();
        let (outputs, inputs) = (devices_of(&menu, OUT), devices_of(&menu, IN));
        (inputs.select)(&mut tray, 2);
        assert_eq!(
            rx.try_recv(),
            Ok(pick("Ryzen HD Audio Controller Analogue Stereo", IN)),
            "the second input, by name: not the fifth row of a list that may have moved"
        );
        (outputs.select)(&mut tray, 3);
        assert_eq!(rx.try_recv(), Ok(pick("Mono Headset", OUT)));
        (inputs.select)(&mut tray, 0);
        assert_eq!(rx.try_recv(), Ok(TrayCommand::Detach(IN)));
        (outputs.select)(&mut tray, 0);
        assert_eq!(rx.try_recv(), Ok(TrayCommand::Detach(OUT)));
        (inputs.select)(&mut tray, 7);
        assert!(rx.try_recv().is_err(), "a row past the group sends nothing");
    }

    #[test]
    fn outputs_only_makes_the_playback_submenu_alone() {
        // The usual case on a machine with no microphone.
        let (tray, _rx) = with_state(TrayState {
            devices: vec![
                device("Built-in Audio Analogue Stereo", OUT),
                device("Mono Headset", OUT),
            ],
            output: TrayLane {
                device: Some(0),
                ..populated().output
            },
            input: TrayLane {
                device: None,
                ..populated().input
            },
            ..populated()
        });
        let menu = tray.menu();
        assert_eq!(devices_of(&menu, OUT).selected, 1);
        let labels = labels(&menu);
        assert!(
            !labels.contains(&tr("Recording Device Select")),
            "{labels:?}"
        );
    }

    #[test]
    fn inputs_only_makes_the_recording_submenu_alone() {
        let (tray, _rx) = with_state(TrayState {
            devices: vec![device("Microphone", IN)],
            output: TrayLane {
                device: None,
                ..populated().output
            },
            input: TrayLane {
                device: Some(0),
                ..populated().input
            },
            ..populated()
        });
        let menu = tray.menu();
        assert_eq!(devices_of(&menu, IN).selected, 1);
        let labels = labels(&menu);
        assert!(
            !labels.contains(&tr("Playback Device Select")),
            "{labels:?}"
        );
        assert_eq!(
            labels.iter().filter(|label| *label == "---").count(),
            2,
            "the one submenu still sits between the section's separators: {labels:?}"
        );
    }

    #[test]
    fn the_device_section_disappears_when_there_are_no_devices() {
        let mut state = populated();
        state.devices.clear();
        state.output.device = None;
        let (tray, _rx) = with_state(state);
        let labels = labels(&tray.menu());
        assert!(!labels.contains(&tr("Playback Device Select")));
        assert!(!labels.contains(&tr("Recording Device Select")));
        assert!(
            !labels.contains(&"---".to_owned()),
            "and so do its separators"
        );
    }

    #[test]
    fn the_theme_submenu_ticks_the_current_mode_in_the_enum_order() {
        // `FxThemeMode { Dark = 0, Light }` (`FxTheme.h:28`).
        let (tray, _rx) = with_state(populated());
        let menu = tray.menu();
        let group = radio_groups(submenu_of(&menu, "Theme"))[0];
        assert_eq!(options(group), vec!["Dark", "Light"]);
        assert_eq!(group.selected, 0);

        let (light, _rx) = with_state(TrayState {
            theme: ThemeMode::Light,
            ..populated()
        });
        let menu = light.menu();
        assert_eq!(radio_groups(submenu_of(&menu, "Theme"))[0].selected, 1);
    }

    #[test]
    fn a_custom_preset_hides_theme_submenu_and_interface_restores_it_with_the_effective_tick() {
        let (tray, _rx) = with_state(TrayState {
            theme: ThemeMode::Light,
            theme_preset: ThemePreset::Nord,
            ..populated()
        });
        let labels = labels(&tray.menu());
        assert!(
            !labels.contains(&tr("Theme")),
            "a custom preset hides Dark/Light: {labels:?}"
        );

        // At Interface the palette falls back to Default, where the stored Light mode shows.
        for level in [WindowsParity::Interface, WindowsParity::Sound] {
            let (tray, _rx) = with_state(TrayState {
                theme: ThemeMode::Light,
                theme_preset: ThemePreset::Nord,
                windows_parity: level,
                ..populated()
            });
            let menu = tray.menu();
            let group = radio_groups(submenu_of(&menu, &tr("Theme")))[0];
            assert_eq!(options(group), vec!["Dark", "Light"], "{level:?}");
            assert_eq!(group.selected, 1, "{level:?}: Light is effective");
        }
    }

    #[test]
    fn every_clickable_item_reports_a_command_and_changes_nothing_itself() {
        let (mut tray, rx) = with_state(populated());
        let menu = tray.menu();

        activate(&menu, "Open", &mut tray);
        assert_eq!(rx.try_recv(), Ok(TrayCommand::Open));

        activate(&menu, "Turn Off", &mut tray);
        assert_eq!(rx.try_recv(), Ok(TrayCommand::SetPower(false)));
        assert!(
            tray.state().power,
            "the tray mirrors the application; it does not decide"
        );

        activate(&menu, "Settings", &mut tray);
        assert_eq!(rx.try_recv(), Ok(TrayCommand::OpenSettings));

        activate(&menu, "Exit", &mut tray);
        assert_eq!(rx.try_recv(), Ok(TrayCommand::Exit));

        let theme = submenu_of(&menu, "Theme");
        (radio_groups(theme)[0].select)(&mut tray, 1);
        assert_eq!(rx.try_recv(), Ok(TrayCommand::SetTheme(ThemeMode::Light)));

        (devices_of(&menu, OUT).select)(&mut tray, 2);
        assert_eq!(
            rx.try_recv(),
            Ok(pick(
                "HDMI / DisplayPort 3 Output That Goes On Forever",
                OUT
            ))
        );
        assert_eq!(tray.state(), &populated(), "the mirror is as it was drawn");
    }

    #[test]
    fn a_click_wakes_the_gui_thread_to_carry_it_out() {
        let waker = crate::wake::Waker::new();
        let (tx, rx) = unbounded();
        let mut tray = FxTray::new(populated(), WakingSender::new(tx, waker.clone()));
        tray.activate(0, 0);
        assert_eq!(rx.try_recv(), Ok(TrayCommand::ToggleWindow));
        assert_eq!(
            waker.pending().len(),
            1,
            "the pump is told there is something to do"
        );
    }

    #[test]
    fn a_left_click_toggles_the_window_rather_than_opening_it() {
        // `NIN_SELECT` at `FxSystemTrayView.cpp:446-455` hides a visible window.
        let (mut tray, rx) = with_state(populated());
        tray.activate(0, 0);
        assert_eq!(rx.try_recv(), Ok(TrayCommand::ToggleWindow));

        tray.secondary_activate(0, 0);
        assert!(
            rx.try_recv().is_err(),
            "the original binds no middle click (`:434-478`)"
        );
    }

    #[test]
    fn the_icon_follows_the_windows_state_machine() {
        assert_eq!(TrayIcon::of(false, false), TrayIcon::Off);
        assert_eq!(TrayIcon::of(false, true), TrayIcon::Off);
        assert_eq!(TrayIcon::of(true, false), TrayIcon::On);
        assert_eq!(TrayIcon::of(true, true), TrayIcon::Processing);
        assert_eq!(TrayIcon::Off.name(), "io.github.blackixxce12.CrossFX-off");
        assert_eq!(TrayIcon::On.name(), "io.github.blackixxce12.CrossFX-on");
        assert_eq!(
            TrayIcon::Processing.name(),
            "io.github.blackixxce12.CrossFX-processing"
        );

        let (tray, _rx) = with_state(TrayState {
            processing: true,
            ..populated()
        });
        assert_eq!(tray.icon_name(), ICON_PROCESSING);
        assert_eq!(tray.id(), APP_ID);
        assert_eq!(tray.title(), "CrossFX");
    }

    #[test]
    fn the_tooltip_reads_like_the_windows_one_with_a_line_for_the_microphone() {
        // `FxSystemTrayView.cpp:78-84` — status line, blank line, "Output: " and the device —
        // and the lane the original never had under it.
        let state = both_lanes();
        assert_eq!(
            state.tooltip(),
            "CrossFX is on.\n\nOutput: Built-in Audio Analogue Stereo\n\
             Input: fifine Microphone Analogue Stereo"
        );
        let off = TrayState {
            power: false,
            ..both_lanes()
        };
        assert_eq!(
            off.tooltip(),
            "CrossFX is off.\n\nOutput: Built-in Audio Analogue Stereo\n\
             Input: fifine Microphone Analogue Stereo"
        );

        let (tray, _rx) = with_state(state);
        let tip = tray.tool_tip();
        assert_eq!(tip.title, "CrossFX is on.");
        assert_eq!(
            tip.description,
            "Output: Built-in Audio Analogue Stereo\nInput: fifine Microphone Analogue Stereo"
        );
    }

    #[test]
    fn a_lane_with_no_device_says_off_in_the_tooltip() {
        let state = populated();
        assert_eq!(
            state.device_lines(),
            "Output: Built-in Audio Analogue Stereo\nInput: Off"
        );
        let mut neither = populated();
        neither.output.device = None;
        assert_eq!(neither.device_lines(), "Output: Off\nInput: Off");
    }

    #[test]
    fn the_pixmaps_are_rasterised_at_every_size_as_argb_with_the_corners_left_clear() {
        let pixmaps = TrayPixmaps::rasterised();
        for icon in TrayIcon::ALL {
            let sizes: Vec<i32> = pixmaps.for_icon(icon).iter().map(|p| p.width).collect();
            assert_eq!(
                sizes,
                PIXMAP_SIZES.map(|s| s as i32),
                "{icon:?}: one pixmap per size"
            );
            for pixmap in pixmaps.for_icon(icon) {
                assert_eq!(pixmap.width, pixmap.height);
                assert_eq!(
                    pixmap.data.len(),
                    (pixmap.width * pixmap.height * 4) as usize
                );
                assert_eq!(
                    pixmap.data[0], 0,
                    "{icon:?}: the top-left corner is transparent"
                );
            }
        }
        // The middle, where the diagonal and the wave cross, at 32 pixels: opaque, in the icon's
        // colour, as A R G B.
        let cyan = &pixmaps.processing[3];
        let middle = ((16 * cyan.width + 16) * 4) as usize;
        assert_eq!(&cyan.data[middle..middle + 4], &[0xff, 0x2d, 0xd4, 0xe6]);
        let grey = &pixmaps.off[3];
        assert_eq!(&grey.data[middle..middle + 4], &[0xff, 0x6f, 0x6f, 0x6f]);
    }

    /// What a pixmap list shows: `ksni::Icon` has no `PartialEq`.
    fn pixels(icons: &[Icon]) -> Vec<(i32, i32, &[u8])> {
        icons
            .iter()
            .map(|icon| (icon.width, icon.height, icon.data.as_slice()))
            .collect()
    }

    #[test]
    fn the_pixmaps_follow_the_icon_state_and_an_item_without_them_offers_the_name_alone() {
        let (tray, _rx) = with_state(populated());
        assert!(
            tray.icon_pixmap().is_empty(),
            "with no pixmaps supplied the panel resolves the icon name itself"
        );

        let pixmaps = TrayPixmaps::rasterised();
        let (tray, _rx) = with_state(TrayState {
            processing: true,
            ..populated()
        });
        let tray = tray.with_pixmaps(pixmaps.clone());
        assert_eq!(pixels(&tray.icon_pixmap()), pixels(&pixmaps.processing));
        let (tray, _rx) = with_state(TrayState {
            power: false,
            ..populated()
        });
        let tray = tray.with_pixmaps(pixmaps.clone());
        assert_eq!(pixels(&tray.icon_pixmap()), pixels(&pixmaps.off));
    }

    #[test]
    fn a_short_device_name_is_left_alone_and_a_long_one_loses_its_middle() {
        assert_eq!(truncate_label("Speakers"), "Speakers");
        let at_the_limit = "a".repeat(MENU_LABEL_MAX);
        assert_eq!(truncate_label(&at_the_limit), at_the_limit);
        let too_long = "a".repeat(MENU_LABEL_MAX + 1);
        let truncated = truncate_label(&too_long);
        assert_eq!(truncated.chars().count(), MENU_LABEL_MAX);
        assert!(truncated.contains('…') && !truncated.ends_with('…'));
    }

    #[test]
    fn the_devices_of_one_card_stay_told_apart() {
        // 0.4.0 audit #31: cut at 30, both of these read "Family 17h/19h/1ah HD Audio...", and a
        // graphics card's HDMI outputs all read alike.
        let pairs = [
            (
                "Family 17h/19h/1ah HD Audio Controller Analog Stereo",
                "Family 17h/19h/1ah HD Audio Controller Digital Stereo (IEC958)",
            ),
            (
                "Navi 31 HDMI/DP Audio Controller Digital Stereo (HDMI 2) Output",
                "Navi 31 HDMI/DP Audio Controller Digital Stereo (HDMI 3) Output",
            ),
        ];
        for (a, b) in pairs {
            let (a, b) = (truncate_label(a), truncate_label(b));
            assert_ne!(a, b);
            assert!(a.chars().count() <= MENU_LABEL_MAX, "{a}");
            assert!(b.chars().count() <= MENU_LABEL_MAX, "{b}");
        }
        assert_eq!(
            truncate_label("Navi 31 HDMI/DP Audio Controller Digital Stereo (HDMI 3) Output"),
            "Navi 31 HDMI/DP Audio Control…Digital Stereo (HDMI 3) Output"
        );
    }

    #[test]
    fn at_interface_a_playback_device_is_cut_after_thirty_characters_as_on_windows() {
        // 0.4.0 audit #31 at «Как в оригинальном FxSound LLC» = Interface: `getTruncatedText(name,
        // 30)` (`FxSystemTrayView.cpp:422-432`) keeps the first 27 characters and "...". At Off the
        // same name loses its middle past 60 (above).
        assert_eq!(truncate_label_as_windows("Speakers"), "Speakers");
        let at_the_limit = "a".repeat(WINDOWS_LABEL_MAX);
        assert_eq!(truncate_label_as_windows(&at_the_limit), at_the_limit);
        assert_eq!(
            truncate_label_as_windows("Family 17h/19h/1ah HD Audio Controller Analog Stereo"),
            "Family 17h/19h/1ah HD Audio..."
        );
        assert_eq!(
            truncate_label_as_windows("Встроенное аудио Аналоговый стерео"),
            "Встроенное аудио Аналоговый...",
            "characters, not bytes"
        );

        let long_mic = "Family 17h/19h/1ah HD Audio Controller Analog Stereo Microphone";
        let mut state = both_lanes();
        state.devices[4].name = long_mic.to_owned();
        for level in WindowsParity::ALL {
            let (tray, _rx) = with_state(TrayState {
                windows_parity: level,
                ..state.clone()
            });
            let menu = tray.menu();
            let outputs = options(devices_of(&menu, OUT));
            let inputs = options(devices_of(&menu, IN));
            let hdmi = if level.interface() {
                "HDMI / DisplayPort 3 Output..."
            } else {
                "HDMI / DisplayPort 3 Output That Goes On Forever"
            };
            assert_eq!(
                outputs,
                vec![
                    "Off",
                    "Built-in Audio Analogue Stereo",
                    hdmi,
                    "Mono Headset"
                ],
                "{level:?}"
            );
            assert_eq!(
                inputs[2],
                truncate_label(long_mic),
                "{level:?}: the recording submenu is CrossFX's own and keeps its cut"
            );
        }
    }

    // ---- whether the icon is shown ----------------------------------------------------------
    // ksni 0.3.6 reports changes, not the state: a registration that succeeds calls nothing,
    // one that finds no watcher calls `watcher_offline` before `spawn` returns, and
    // `watcher_online` follows only a watcher's name that had no owner before
    // (`ksni-0.3.6/src/service.rs:82-100`, `:134-165`). The first three tests play that order
    // on the item alone; the last two run the real ksni against a watcher on a private bus.

    #[test]
    fn a_registration_that_ksni_reports_nothing_about_counts_as_shown() {
        // A tray that was running before CrossFX: ksni registers and says nothing. 0.4.0 started
        // the flag at `false` and took it for no tray at all.
        let (tray, _rx) = with_state(TrayState::default());
        let tray = tray.expecting_a_watcher();
        assert!(tray.watcher_flag().load(Ordering::Relaxed));
    }

    #[test]
    fn a_watcher_missing_at_the_start_is_reported_offline_and_the_icon_counts_as_hidden() {
        // GNOME without the AppIndicator extension: the registration fails with ServiceUnknown,
        // and `assume_sni_available` turns that into `watcher_offline` inside `spawn`.
        let (tray, _rx) = with_state(TrayState::default());
        let tray = tray.expecting_a_watcher();
        assert!(
            tray.watcher_offline(ksni::OfflineReason::No),
            "the service keeps waiting for a watcher rather than shutting down"
        );
        assert!(!tray.watcher_flag().load(Ordering::Relaxed));
    }

    #[test]
    fn a_watcher_that_comes_after_one_went_counts_the_icon_as_shown_again() {
        let (tray, _rx) = with_state(TrayState::default());
        let tray = tray.expecting_a_watcher();
        let flag = tray.watcher_flag();
        tray.watcher_offline(ksni::OfflineReason::No);
        tray.watcher_online();
        assert!(flag.load(Ordering::Relaxed));
        tray.watcher_offline(ksni::OfflineReason::No);
        assert!(
            !flag.load(Ordering::Relaxed),
            "a panel restarting hides it again"
        );
    }

    #[test]
    fn an_item_nothing_registered_is_not_shown() {
        let (tray, _rx) = with_state(TrayState::default());
        assert!(!tray.watcher_flag().load(Ordering::Relaxed));
    }

    /// Set, to the private bus's address, in the child process the two tests below run their
    /// body in. ksni connects to `DBUS_SESSION_BUS_ADDRESS` and to nothing else, and setting that
    /// in this process would be unsound with other tests' threads running — and would point them
    /// all at the private bus.
    const TRAY_CHILD_BUS: &str = "CROSSFX_TEST_TRAY_BUS";

    /// A `StatusNotifierWatcher` that takes every item and remembers which registered.
    struct Watcher {
        registered: Arc<std::sync::Mutex<Vec<String>>>,
    }

    #[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
    impl Watcher {
        fn register_status_notifier_item(&self, service: &str) {
            self.registered
                .lock()
                .expect("not poisoned")
                .push(service.to_owned());
        }

        #[zbus(property)]
        fn is_status_notifier_host_registered(&self) -> bool {
            true
        }
    }

    /// A watcher on the bus at `address`, and what has registered with it.
    fn watcher(
        address: &str,
    ) -> (
        crate::private_bus::Client,
        Arc<std::sync::Mutex<Vec<String>>>,
    ) {
        let registered = Arc::new(std::sync::Mutex::new(Vec::new()));
        let connection = crate::private_bus::Client::build(
            zbus::connection::Builder::address(address)
                .name("org.kde.StatusNotifierWatcher")
                .serve_at(
                    "/StatusNotifierWatcher",
                    Watcher {
                        registered: Arc::clone(&registered),
                    },
                ),
        )
        .expect("the watcher is on the bus");
        (connection, registered)
    }

    /// Wait up to ten seconds for `what` to hold.
    fn within_ten_seconds(what: impl Fn() -> bool) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            if what() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        what()
    }

    fn tray_on_the_private_bus() -> TrayHandle {
        let (tx, _rx) = unbounded();
        spawn(TrayState::default(), tx).expect("the item registers on the private bus")
    }

    /// Run the test called `name` again in a child process of this binary, with a private bus of
    /// its own as its session bus, and say whether it ran there. `None` when there is no
    /// `dbus-daemon` to start one.
    fn in_a_child_on_a_private_bus(name: &str) -> Option<()> {
        let bus = crate::private_bus::PrivateBus::start()?;
        let (_, module) = module_path!()
            .split_once("::")
            .expect("a module of the crate");
        let name = format!("{module}::{name}");
        let output =
            crossfx_core::test_support::command(std::env::current_exe().expect("this test binary"))
                .args([name.as_str(), "--exact", "--test-threads=1", "--nocapture"])
                .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
                .env(TRAY_CHILD_BUS, &bus.address)
                .output()
                .expect("the child ran");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success(),
            "the child failed: {stdout}{}",
            String::from_utf8_lossy(&output.stderr),
        );
        // An `--exact` name that matched nothing passes too; the line says the body ran.
        assert!(stdout.contains("tray child ran"), "the child ran no {name}");
        Some(())
    }

    #[test]
    fn a_watcher_already_running_when_the_tray_starts_counts_the_icon_as_shown_at_once() {
        let Ok(address) = std::env::var(TRAY_CHILD_BUS) else {
            let _ = in_a_child_on_a_private_bus(
                "a_watcher_already_running_when_the_tray_starts_counts_the_icon_as_shown_at_once",
            );
            return;
        };
        let (connection, registered) = watcher(&address);
        let tray = tray_on_the_private_bus();
        assert!(
            tray.is_visible(),
            "a tray that was there first is taken for none"
        );
        assert!(within_ten_seconds(|| registered
            .lock()
            .expect("not poisoned")
            .len()
            == 1));

        // The panel restarts: gone, then back.
        connection.close().expect("the watcher leaves the bus");
        assert!(within_ten_seconds(|| !tray.is_visible()));
        let (_connection, registered) = watcher(&address);
        assert!(within_ten_seconds(|| tray.is_visible()));
        assert!(within_ten_seconds(|| registered
            .lock()
            .expect("not poisoned")
            .len()
            == 1));
        tray.shutdown();
        println!("tray child ran");
    }

    #[test]
    fn a_tray_started_before_any_watcher_counts_as_hidden_until_one_comes() {
        let Ok(address) = std::env::var(TRAY_CHILD_BUS) else {
            let _ = in_a_child_on_a_private_bus(
                "a_tray_started_before_any_watcher_counts_as_hidden_until_one_comes",
            );
            return;
        };
        let tray = tray_on_the_private_bus();
        assert!(
            !tray.is_visible(),
            "with no watcher on the bus the icon is shown nowhere"
        );
        let (_connection, registered) = watcher(&address);
        assert!(within_ten_seconds(|| tray.is_visible()));
        assert!(within_ten_seconds(|| registered
            .lock()
            .expect("not poisoned")
            .len()
            == 1));
        tray.shutdown();
        println!("tray child ran");
    }
}

// The theme rows' visibility and effective mode: both systems' trays use the same mirror.
#[cfg(test)]
mod theme_tests {
    use super::*;

    #[test]
    fn a_custom_preset_hides_the_mode_rows_and_parity_gives_way_to_the_default_palette() {
        let mut state = TrayState {
            theme: ThemeMode::Light,
            theme_preset: ThemePreset::Nord,
            ..TrayState::default()
        };
        assert!(!state.shows_theme_modes());
        assert_eq!(state.effective_theme_preset(), ThemePreset::Nord);
        assert_eq!(
            state.effective_theme_mode(),
            ThemeMode::Dark,
            "a custom preset is dark-only, whatever the stored mode says"
        );

        for level in [WindowsParity::Interface, WindowsParity::Sound] {
            state.windows_parity = level;
            assert!(
                state.shows_theme_modes(),
                "{level:?}: the palette gives way to Default, so the rows come back"
            );
            assert_eq!(state.effective_theme_preset(), ThemePreset::Default);
            assert_eq!(
                state.effective_theme_mode(),
                ThemeMode::Light,
                "{level:?}: the stored Light is visible again"
            );
        }

        // With the Default preset the stored mode counts at every level.
        let default = TrayState {
            theme: ThemeMode::Light,
            theme_preset: ThemePreset::Default,
            ..TrayState::default()
        };
        assert!(default.shows_theme_modes());
        assert_eq!(default.effective_theme_mode(), ThemeMode::Light);
    }
}

// The names, on every system: the Windows notification area and the toasts draw the same icons.
#[cfg(test)]
mod name_tests {
    use super::{APP_ID, ICON_OFF, ICON_ON, ICON_PROCESSING};

    /// The tray goes by CrossFX's names: the item's id is the application id, and each status
    /// icon is that id and its state, as `assets/icons/status/` and the packages name the files.
    #[test]
    fn the_tray_item_and_its_icons_are_named_after_the_application_id() {
        assert_eq!(APP_ID, crossfx_core::identity::APP_ID);
        for (icon, state) in [
            (ICON_OFF, "off"),
            (ICON_ON, "on"),
            (ICON_PROCESSING, "processing"),
        ] {
            assert_eq!(icon, format!("{APP_ID}-{state}"));
        }
    }
}

// The speed modes' rows, line and badge: both systems' trays draw them from here.
#[cfg(test)]
mod speed_tests {
    use super::*;

    fn speed(mode: SpeedMode, rate: Option<f64>) -> TraySpeed {
        TraySpeed {
            hidden: false,
            mode,
            rate: rate.map(crossfx_ui::speed::hundredths),
            wide: false,
            effective: mode,
            remember: false,
            script_missing: false,
        }
    }

    /// Each row as its label, `[x] ` before a ticked one, `(…)` around a greyed one, `---` for the
    /// separator.
    fn shown(rows: &[SpeedRow]) -> Vec<String> {
        rows.iter()
            .map(|row| match row {
                SpeedRow::Check { label, checked, .. } => {
                    format!("{}{label}", if *checked { "[x] " } else { "" })
                }
                SpeedRow::Greyed { label, .. } => format!("({label})"),
                SpeedRow::Install { label } => label.clone(),
                SpeedRow::Separator => "---".to_owned(),
            })
            .collect()
    }

    #[test]
    fn the_submenu_lists_the_modes_then_the_selected_rate_modes_quick_values() {
        assert_eq!(
            shown(&speed_rows(&speed(SpeedMode::Original, None))),
            ["[x] Normal", "Slowed", "Speed", "Slowed + Reverb"],
            "no rates for Normal"
        );
        assert_eq!(
            shown(&speed_rows(&speed(SpeedMode::Slowed, Some(0.85)))),
            [
                "Normal",
                "[x] Slowed",
                "Speed",
                "Slowed + Reverb",
                "---",
                "0.75×",
                "0.80×",
                "[x] 0.85×",
                "0.90×"
            ]
        );
        let rows = speed_rows(&speed(SpeedMode::Speed, Some(1.25)));
        assert_eq!(
            shown(&rows)[5..],
            ["1.15×", "1.20×", "[x] 1.25×", "1.30×", "1.35×"]
        );
        // Each row sends its mode, or its rate for the mode the menu was drawn for.
        let commands: Vec<TrayCommand> = rows
            .iter()
            .filter_map(|row| match row {
                SpeedRow::Check { command, .. } => Some(command.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(commands[0], TrayCommand::SetSpeedMode(SpeedMode::Original));
        assert_eq!(
            commands[3],
            TrayCommand::SetSpeedMode(SpeedMode::SlowedReverb)
        );
        assert_eq!(
            commands[4],
            TrayCommand::SetSpeedRate(SpeedMode::Speed, 115)
        );
        assert_eq!(
            commands[8],
            TrayCommand::SetSpeedRate(SpeedMode::Speed, 135)
        );
        // Hidden: nothing at all.
        let hidden = TraySpeed {
            hidden: true,
            ..speed(SpeedMode::Slowed, Some(0.85))
        };
        assert!(speed_rows(&hidden).is_empty());
    }

    #[test]
    fn without_a_script_the_rate_modes_are_greyed_and_the_install_row_follows_them() {
        let mut state = speed(SpeedMode::Original, None);
        state.script_missing = true;
        assert_eq!(
            shown(&speed_rows(&state)),
            [
                "[x] Normal",
                "(Slowed)",
                "(Speed)",
                "(Slowed + Reverb)",
                "---",
                "Install the browser script…"
            ]
        );
        // A remembered mode stays ticked and keeps its rates.
        let mut state = speed(SpeedMode::Slowed, Some(0.85));
        state.script_missing = true;
        assert_eq!(
            shown(&speed_rows(&state)),
            [
                "Normal",
                "[x] Slowed",
                "(Speed)",
                "(Slowed + Reverb)",
                "---",
                "Install the browser script…",
                "---",
                "0.75×",
                "0.80×",
                "[x] 0.85×",
                "0.90×"
            ]
        );
        state.hidden = true;
        assert!(speed_rows(&state).is_empty());
    }

    #[test]
    fn an_off_step_rate_is_one_extra_ticked_row_that_goes_once_a_quick_value_is_chosen() {
        assert_eq!(
            shown(&speed_rows(&speed(SpeedMode::SlowedReverb, Some(0.83))))[5..],
            ["0.75×", "0.80×", "[x] 0.83×", "0.85×", "0.90×"]
        );
        assert_eq!(
            shown(&speed_rows(&speed(SpeedMode::SlowedReverb, Some(0.80))))[5..],
            ["0.75×", "[x] 0.80×", "0.85×", "0.90×"]
        );
    }

    #[test]
    fn the_wide_range_has_quick_values_of_its_own() {
        let wide = |mode, rate| {
            let speed = TraySpeed {
                wide: true,
                ..speed(mode, rate)
            };
            shown(&speed_rows(&speed))
        };
        assert_eq!(
            wide(SpeedMode::Speed, Some(3.0))[5..],
            ["1.25×", "1.50×", "2.00×", "[x] 3.00×", "4.00×"]
        );
        assert_eq!(
            wide(SpeedMode::Slowed, Some(0.3))[5..],
            ["0.25×", "[x] 0.30×", "0.50×", "0.75×", "0.85×"]
        );
        assert_eq!(wide(SpeedMode::Original, None).len(), 4);
    }

    #[test]
    fn the_tooltip_names_the_mode_in_effect_and_its_rate_while_it_is_not_normal() {
        let mut state = TrayState {
            speed: speed(SpeedMode::Slowed, Some(0.85)),
            ..TrayState::default()
        };
        let tip = state.tooltip();
        assert!(
            tip.starts_with("CrossFX is on.\nSpeed mode: Slowed, 0.85×\n\n"),
            "{tip}"
        );
        // The power off: Normal in effect, no line.
        state.speed.effective = SpeedMode::Original;
        assert!(
            !state.tooltip().contains("Speed mode"),
            "{}",
            state.tooltip()
        );
        state.speed.effective = SpeedMode::Slowed;
        state.speed.hidden = true;
        assert!(!state.tooltip().contains("Speed mode"));
    }

    #[test]
    fn the_badge_follows_remembering_and_the_mode_in_effect() {
        for remember in [false, true] {
            for hidden in [false, true] {
                for effective in SpeedMode::ALL {
                    let speed = TraySpeed {
                        hidden,
                        mode: effective,
                        rate: None,
                        wide: false,
                        effective,
                        remember,
                        script_missing: false,
                    };
                    let expected = match effective {
                        _ if !remember || hidden => None,
                        SpeedMode::Original => None,
                        SpeedMode::Slowed | SpeedMode::SlowedReverb => Some(SpeedBadge::Down),
                        SpeedMode::Speed => Some(SpeedBadge::Up),
                    };
                    assert_eq!(speed.badge(), expected, "{speed:?}");
                    let state = TrayState {
                        speed,
                        ..TrayState::default()
                    };
                    assert_eq!(state.badge(), expected);
                }
            }
        }
    }

    /// The count of dark pixels (the arrow and the rim) in each row of the badge's corner, from
    /// its top.
    fn ink_rows(rgba: &[u8], size: u32) -> Vec<usize> {
        let (start, side) = badge_corner(size);
        (start..start + side)
            .map(|y| {
                (start..start + side)
                    .filter(|&x| {
                        let at = ((y * size + x) * 4) as usize;
                        let p = &rgba[at..at + 4];
                        p[3] > 200 && u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]) < 150
                    })
                    .count()
            })
            .collect()
    }

    #[test]
    fn the_badge_changes_only_the_icons_corner_at_every_size_and_points_the_right_way() {
        for size in PIXMAP_SIZES.into_iter().chain([20, 40]) {
            for icon in TrayIcon::ALL {
                let plain = badged_rgba(icon, size, None).expect("the icon draws");
                assert_eq!(plain, rasterise_rgba(icon.svg(), size).unwrap());
                let (start, side) = badge_corner(size);
                assert!(side * 2 > size && side < size, "{size}: {side}");
                for badge in [SpeedBadge::Down, SpeedBadge::Up] {
                    let marked = badged_rgba(icon, size, Some(badge)).unwrap();
                    assert_eq!(marked.len(), plain.len());
                    let mut changed_inside = 0;
                    for y in 0..size {
                        for x in 0..size {
                            let at = ((y * size + x) * 4) as usize;
                            let inside = x >= start && y >= start;
                            if marked[at..at + 4] != plain[at..at + 4] {
                                assert!(inside, "{size} {icon:?} {badge:?}: ({x}, {y}) changed");
                                changed_inside += 1;
                            }
                        }
                    }
                    assert!(changed_inside > 0, "{size} {icon:?} {badge:?}");
                    // The disc's cyan is there, opaque.
                    let cyan = marked
                        .chunks(4)
                        .any(|p| p[3] == 255 && p[0] < 0x60 && p[1] > 0xb0 && p[2] > 0xc0);
                    assert!(cyan, "{size} {icon:?} {badge:?}: no cyan");
                }
                // Down points down: its head, the larger part of the arrow, is in the lower half of the
                // disc, Up's in the upper one; the rim is the same in both halves. Up is Down upside
                // down.
                if size >= 22 {
                    let halves = |badge| {
                        let rows = ink_rows(&badged_rgba(icon, size, Some(badge)).unwrap(), size);
                        let half = rows.len() / 2;
                        let top: usize = rows[..half].iter().sum();
                        let bottom: usize = rows[rows.len() - half..].iter().sum();
                        (top, bottom)
                    };
                    let (top, bottom) = halves(SpeedBadge::Down);
                    assert!(
                        bottom > top,
                        "{size} {icon:?}: down {top} above, {bottom} below"
                    );
                    let (top, bottom) = halves(SpeedBadge::Up);
                    assert!(
                        top > bottom,
                        "{size} {icon:?}: up {top} above, {bottom} below"
                    );
                    // On nothing, Up is Down upside down, pixel for pixel.
                    let blank = |badge| {
                        let mut rgba = vec![0_u8; (size * size * 4) as usize];
                        draw_badge(&mut rgba, size, badge);
                        rgba
                    };
                    let (down, up) = (blank(SpeedBadge::Down), blank(SpeedBadge::Up));
                    let row = (size * 4) as usize;
                    // Flipped about the disc's centre, the corner's: the corner's rows swap.
                    let (start, side) = badge_corner(size);
                    for y in 0..side {
                        let a = ((start + y) * size * 4) as usize;
                        let b = ((start + side - 1 - y) * size * 4) as usize;
                        assert_eq!(
                            up[a..a + row],
                            down[b..b + row],
                            "{size}: row {y} of the corner"
                        );
                    }
                }
            }
        }
        // A buffer of the wrong length is left alone.
        let mut short = vec![0_u8; 10];
        draw_badge(&mut short, 16, SpeedBadge::Up);
        assert_eq!(short, vec![0_u8; 10]);
    }
}
