//! Dialogs in windows of their own, as the original has them (design of 1.3.1,
//! `crossfx_app::win::dialog` for what that takes of Windows).
//!
//! On Windows only: on Linux eframe's second window stays empty on some of the desktops there are
//! (`ARCHITECTURE.md`, "no second window"), and the dialogs are drawn inside the main window,
//! which grows for them. The same is done here for as long as the main window is up once a window
//! for a dialog could not be had ([`OwnWindows::refuse`]).
//!
//! [`Shell::show_window`] is the whole of it for a dialog: it says what the dialog is called, how
//! large it is, and draws it. The rest is the same for all of them:
//!
//! - **They stand one over another**, in the order `Shell::draw` shows them. Each is owned by the
//!   one under it and the first by the main window, so Windows keeps them so, off the taskbar, and
//!   minimises and hides them together (with some help: `dialog_window` in `win/dialog.rs`). Windows
//!   also destroys what a destroyed window owned, which eframe does not expect of its windows: one that stays is given another owner before the one
//!   under it goes ([`Shell::settle_windows`]).
//! - **Only the top one answers**, as the original's modal ones do. The others, and the main window
//!   but for what moves, minimises and hides it, get no clicks, no wheel and no keys; an Escape
//!   pressed there is the top one's, and so is the focus once it comes there.
//! - **Before one goes, the one under it takes over** ([`System::hand_on`]). Windows may turn to
//!   another program instead, whose window then covers the main one.
//! - **A window that loses the focus lets go** of whatever is held in it: Windows sends the button's
//!   release to nobody then, and "Hold to compare" would hold for ever.
//! - **The root draws them.** eframe calls a child's ui within the main window's, and only it asks
//!   for the next frame: `request_repaint_of(ViewportId::ROOT)`.

use crate::Shell;
use crossfx_core::identity;
use crossfx_ui::{dialogs::SHADOW_WIDTH, widgets::combo};
use eframe::egui::{self, ViewportBuilder, ViewportCommand, ViewportId};

/// Whether dialogs get windows of their own here.
pub const OWN_WINDOWS: bool = cfg!(windows);

/// A dialog with a window of its own, the lowest first: they stand one over another in this order,
/// in which `Shell::draw` shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pane {
    /// One for the others to stand over.
    #[cfg(test)]
    Under,
    /// Settings, with the dialogs of its own that are drawn inside it.
    Settings,
    /// The list of changes, from Settings.
    Changelog,
    /// The microphone's calibration, from Settings.
    Calibration,
    /// The calibration of speakers and headphones, from Settings.
    OutputCalibration,
    /// Import Presets, from the menu, and Settings may be asked for under it in the tray.
    Import,
    /// The message box over that.
    ImportBox,
    /// Export Presets, likewise.
    Export,
    /// The message box over that.
    ExportBox,
    /// The question in `Shell::confirm`.
    Question,
}

impl Pane {
    /// Every one of them.
    const ALL: [Self; 9] = [
        Self::Settings,
        Self::Changelog,
        Self::Calibration,
        Self::OutputCalibration,
        Self::Import,
        Self::ImportBox,
        Self::Export,
        Self::ExportBox,
        Self::Question,
    ];

    /// Whether files may be dropped on its window. One answer for as long as the window is there:
    /// eframe would make it anew for another.
    fn takes_files(self) -> bool {
        self == Self::OutputCalibration
    }
}

/// What the windows need of the system past what eframe does. A window is named by the id egui has
/// for it; the main one is [`ViewportId::ROOT`].
pub trait System {
    /// Whether one more window can be made and drawn in. eframe panics over one that cannot.
    fn can_open(&mut self) -> bool;
    /// `id` has just been made, hidden, with the title `title`, which no other window has: take
    /// away what does not go with a dialog, and put it in the middle of `over`. `false` when it is
    /// not to be found.
    fn adopt(&mut self, id: ViewportId, title: &str, over: ViewportId) -> bool;
    /// Keep `id` over `owner` from now on.
    fn set_owner(&mut self, id: ViewportId, owner: ViewportId);
    /// `id` has just grown, downwards as windows do: move it up by what of it is past the bottom of
    /// its display.
    fn keep_in_sight(&mut self, id: ViewportId);
    /// Turn the keyboard to `id`, and say whether it went there: Windows may leave it to the
    /// program the user is in.
    fn focus(&mut self, id: ViewportId) -> bool;
    /// The windows `gone` are about to go: if the user is in one of them, turn to `next`. Windows
    /// may turn to another program's window, and leave the main one under it.
    fn hand_on(&mut self, gone: &[ViewportId], next: ViewportId);
    /// The window `id` is about to go.
    fn forget(&mut self, id: ViewportId);
    /// Whether the user is in one of CrossFX's windows.
    fn is_program_active(&self) -> bool;
}

/// One window, from its first frame to its last.
struct OwnWindow {
    pane: Pane,
    id: ViewportId,
    /// The title it is made with, for [`System::adopt`].
    made_as: String,
    /// Whether it takes the focus as it comes up: not from another program.
    active: bool,
    /// The main window's frame [`System::adopt`] had it in.
    adopted: Option<u64>,
    /// The one it was told to show itself in, which it does at the end of it.
    shown: Option<u64>,
    /// The pixels to a point its size was last asked for at: the display's, and the main window's
    /// zoom.
    scale: Option<f32>,
    /// The height it had when last seen, in points.
    height: f32,
    /// The window it is over.
    owner: Option<ViewportId>,
}

/// The dialogs' windows.
#[derive(Default)]
pub struct OwnWindows {
    /// `None` where dialogs are drawn inside the main window.
    system: Option<Box<dyn System>>,
    /// A window could not be had: no more are asked for.
    refused: bool,
    /// The windows there are, the lowest first, but those that `drawn` has already.
    standing: Vec<OwnWindow>,
    /// Those this frame has drawn so far.
    drawn: Vec<OwnWindow>,
    /// How many windows there have been: each has an id of its own, and nothing egui remembers of
    /// an earlier one is taken for it.
    made: u64,
    /// The first frame of the main window, which comes up with it: a dialog waits for the next.
    first_frame: Option<u64>,
    /// Escape was pressed in the main window or a lower dialog.
    escape: bool,
    /// The focus was in the main window or a lower dialog, and the top one has been given it.
    handed: bool,
}

/// What a dialog is told as it draws itself in its window.
#[derive(Debug, Clone, Copy)]
pub struct Within {
    /// The dialog's rectangle, its shadow included.
    pub outer: egui::Rect,
    /// Escape was pressed for it. It is among the window's own input too, wherever it was pressed.
    pub escaped: bool,
    /// The system asks for it to close: Alt+F4.
    pub closes: bool,
    /// No other dialog is over it, or about to come up there. What one that is not on top reports
    /// does not count.
    pub on_top: bool,
    /// Its window has the focus.
    pub focused: bool,
    /// Its window has just lost the focus, and nothing in it is held any more.
    pub let_go: bool,
}

/// Where [`Shell::show_window`] has drawn a dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drawn {
    /// Nowhere: it is for the caller to draw it inside the main window.
    Inside,
    /// Nowhere yet, or not now: its window waits for the main one.
    Later,
    /// In its window.
    InWindow,
}

impl OwnWindows {
    /// Windows for the dialogs, with the help of `system`.
    pub fn new(system: Box<dyn System>) -> Self {
        Self {
            system: Some(system),
            ..Self::default()
        }
    }

    /// Whether the dialogs are in windows of their own.
    pub fn are_used(&self) -> bool {
        self.system.is_some() && !self.refused
    }

    /// Whether the user is in one of CrossFX's windows, by the system's word. egui's, which it has
    /// of each window apart and of the dialogs' a frame late, has moments with the focus nowhere
    /// as it goes from one of them to another.
    pub fn is_program_active(&self) -> Option<bool> {
        self.system
            .as_ref()
            .map(|system| system.is_program_active())
    }

    /// Take the keys and the wheel from the main window's coming frame while there is a dialog over
    /// it. Escape is the top dialog's. What keeps the clicks away would not keep the wheel: a list
    /// scrolls under whatever lies over it in its own layer.
    ///
    /// A frame that runs the logic alone hands its input on to the next, which has none left here.
    pub fn take_keys(&mut self, input: &mut egui::RawInput) {
        if !self.are_used() || self.standing.is_empty() {
            return;
        }
        self.escape |= input.events.iter().any(is_escape);
        (input.events)
            .retain(|event| !is_typed(event) && !matches!(event, egui::Event::MouseWheel { .. }));
    }

    /// Ask once whether a window for one more dialog can be had.
    fn can_open(&mut self) -> bool {
        let can = self.system.as_mut().is_some_and(|system| system.can_open());
        if !can {
            self.refuse();
        }
        can
    }

    /// Every dialog is drawn inside the main window from here on: one there and another in a window
    /// would have the one under it answer.
    fn refuse(&mut self) {
        log::warn!("the dialogs are drawn inside the main window");
        self.refused = true;
    }

    /// Bring the top dialog's window to the front with the keyboard, for `--show` and the like, and
    /// say whether it is there now. egui's own request to the main window, for when it is not, makes
    /// up a press of Alt, and a row of Settings that records a shortcut would take that for the
    /// user's. One records only while the user is in it, and then this does not fail.
    pub fn raise(&mut self) -> bool {
        let top = self.standing.last().filter(|top| top.shown.is_some());
        (top.zip(self.system.as_mut())).is_some_and(|(top, system)| system.focus(top.id))
    }

    /// Whether there are windows of dialogs.
    pub fn stand(&self) -> bool {
        !self.standing.is_empty() || !self.drawn.is_empty()
    }

    /// The window `pane` had at the end of the last frame.
    #[cfg(test)]
    pub fn window(&self, pane: Pane) -> Option<ViewportId> {
        let mut standing = self.standing.iter();
        standing.find(|window| window.pane == pane).map(|it| it.id)
    }

    /// The top one of the windows there were at the end of the last frame.
    #[cfg(test)]
    pub fn top(&self) -> Option<ViewportId> {
        self.standing.last().map(|window| window.id)
    }
}

/// Escape, for a dialog that has it from another window.
const ESCAPE: egui::Event = egui::Event::Key {
    key: egui::Key::Escape,
    physical_key: None,
    pressed: true,
    repeat: false,
    modifiers: egui::Modifiers::NONE,
};

fn is_escape(event: &egui::Event) -> bool {
    matches!(
        event,
        egui::Event::Key {
            key: egui::Key::Escape,
            pressed: true,
            ..
        }
    )
}

/// Whether `event` is one for a window that may be typed in, or operated without the pointer. The
/// release of a key is let through: a key held as the dialog came up must not stay down.
fn is_typed(event: &egui::Event) -> bool {
    use egui::Event;
    matches!(
        event,
        Event::Key { pressed: true, .. }
            | Event::Text(_)
            | Event::Copy
            | Event::Cut
            | Event::Paste(_)
            | Event::PasteImage(_)
            | Event::Ime(_)
            | Event::AccessKitActionRequest(_)
    )
}

/// Let go of whatever the pointer holds in the window drawn now, as if the button had come up. A
/// widget held by a press alone is so until the next pass: what must stop now is told so.
fn let_go(ctx: &egui::Context) {
    ctx.stop_dragging();
    ctx.input_mut(|input| input.pointer = egui::PointerState::default());
}

impl Shell<'_> {
    /// Whether `pane` is open, wherever it is drawn.
    fn is_open(&self, pane: Pane) -> bool {
        match pane {
            #[cfg(test)]
            Pane::Under => false,
            Pane::Settings => self.settings.is_some(),
            Pane::Changelog => self.changelog,
            Pane::Calibration => self.calibration.is_some(),
            Pane::OutputCalibration => self.output_calibration.is_some(),
            Pane::Import => self.import.is_some(),
            Pane::ImportBox => (self.import.as_ref()).is_some_and(|it| it.notice.is_some()),
            Pane::Export => self.export.is_some(),
            Pane::ExportBox => (self.export.as_ref()).is_some_and(|it| it.has_box()),
            Pane::Question => self.confirm.is_some(),
        }
    }

    /// Whether any of the dialogs is open, wherever it is drawn.
    pub fn is_any_open(&self) -> bool {
        Pane::ALL.into_iter().any(|pane| self.is_open(pane))
    }

    /// Whether a dialog that stands over `pane` is open: `pane` answers nothing then.
    pub fn is_covered(&self, pane: Pane) -> bool {
        let mut over = Pane::ALL.into_iter().filter(|over| *over > pane);
        over.any(|over| self.is_open(over))
    }

    /// The main window is about to be drawn, and the dialogs' in it.
    pub fn begin_windows(&mut self, ctx: &egui::Context) {
        let frame = ctx.cumulative_frame_nr();
        self.windows.first_frame.get_or_insert(frame);
    }

    /// Draw `pane` in its window, of `size` points and called `title`, making the window first if
    /// there is none. It goes with the first frame that does not call this.
    ///
    /// `draw` draws the dialog and says whether a drag of its title bar began. egui may run it more
    /// than once for a frame, and the input is there the first time alone: what the user did is to
    /// be gathered from all of them, and acted on after this returns.
    pub fn show_window(
        &mut self,
        ctx: &egui::Context,
        pane: Pane,
        title: &str,
        size: egui::Vec2,
        draw: &mut dyn FnMut(&mut Self, &mut egui::Ui, &Within) -> bool,
    ) -> Drawn {
        if !self.windows.are_used() {
            return Drawn::Inside;
        }
        // Not of the pass: egui may draw the main window more than once for a frame too.
        let frame = ctx.cumulative_frame_nr();
        let covered = self.is_covered(pane);
        let there = (self.windows.standing.iter()).position(|window| window.pane == pane);
        let mut window = if let Some(at) = there {
            self.windows.standing.remove(at)
        } else {
            let first = self.windows.first_frame == Some(frame);
            // By the system's word too: asked to come back in this very frame, the main window has
            // not yet, and there is nowhere to put another. It asks for the next frame itself.
            let minimised = ctx.input(|input| input.viewport().minimized) == Some(true);
            if first || self.minimised || minimised {
                if first {
                    ctx.request_repaint();
                }
                return Drawn::Later;
            }
            if !self.windows.can_open() {
                ctx.request_repaint();
                return Drawn::Inside;
            }
            // The lists of the windows under it close, as they would for a click elsewhere. Only
            // now: egui closes those of every window at once, and later the new one has its own.
            egui::Popup::close_all(ctx);
            if !covered {
                // One pressed before the user has seen it is no answer to it.
                self.windows.escape = false;
            }
            self.windows.new_window(pane, size.y, covered)
        };

        let builder = ViewportBuilder::default()
            .with_title(if window.shown.is_some() {
                title
            } else {
                &window.made_as
            })
            .with_inner_size(size)
            // Shown by a command once it has been drawn and put in its place.
            .with_visible(false)
            // Never another value for the same window: eframe would make it anew.
            .with_active(window.active)
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(false)
            .with_minimize_button(false)
            .with_maximize_button(false)
            .with_taskbar(false)
            .with_drag_and_drop(pane.takes_files());
        let id = window.id;
        if self.minimised {
            // It is hidden with the main window, and would be closed if it were left out.
            ctx.show_viewport_immediate(id, builder, |ui, _| let_go(ui.ctx()));
            self.windows.drawn.push(window);
            return Drawn::Later;
        }

        let on_top = self.windows.standing.is_empty() && !covered;
        // Pressed elsewhere. To be given once, for this may be drawn twice.
        let mut escape = on_top && std::mem::take(&mut self.windows.escape);
        // It comes up in the middle of the one under it, which the user may have moved, to another
        // display too; not of one that is itself being put in its place in this frame.
        let below = (self.windows.drawn.last())
            .filter(|window| window.shown.is_some_and(|shown| shown < frame))
            .map_or(ViewportId::ROOT, |window| window.id);
        let scale_below = ctx.input_for(below, |input| input.viewport().native_pixels_per_point);
        ctx.show_viewport_immediate(id, builder, |ui, _| {
            let ctx = ui.ctx().clone();
            let scale = Some(ctx.pixels_per_point());
            // Made on a display of another scale than the one it goes to, it is moved there now, and
            // its next frame is the first of the right size.
            let adopted = window.adopted.is_some_and(|adopted| adopted < frame);
            let settled = adopted || ctx.native_pixels_per_point() == scale_below;
            if window.scale.is_some() && window.scale != scale {
                // On a display of another scale, or zoomed: the size goes out again.
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
            }
            window.scale = scale;
            if window.adopted.is_none()
                && !self.windows.refused
                && let Some(system) = &mut self.windows.system
            {
                if system.adopt(id, &window.made_as, below) {
                    window.adopted = Some(frame);
                } else {
                    self.windows.refuse();
                }
            }
            if self.windows.refused {
                // It goes unseen, with the first frame that does not call it.
                return;
            }
            if !settled {
                ctx.request_repaint_of(ViewportId::ROOT);
            } else if window.shown.is_none() {
                ctx.send_viewport_cmd(ViewportCommand::Title(title.to_owned()));
                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                window.shown = Some(frame);
            }

            let lost =
                ctx.input(|input| (input.events).contains(&egui::Event::WindowFocused(false)));
            if lost {
                let_go(&ctx);
            }
            let given = std::mem::take(&mut escape);
            let (escaped, closes, focused) = ctx.input_mut(|input| {
                let escaped = input.events.iter().any(is_escape);
                if given && !escaped {
                    input.events.push(ESCAPE);
                }
                if !on_top {
                    input.events.retain(|event| !is_typed(event));
                    // The wheel, which egui has made this of before the frame began.
                    input.smooth_scroll_delta = egui::Vec2::ZERO;
                }
                let window = input.viewport();
                let focused = window.focused == Some(true);
                (escaped, window.close_requested(), focused)
            });
            let outer = egui::Rect::from_min_size(ui.max_rect().min, size);
            let within = Within {
                outer,
                escaped: on_top && (given || escaped),
                closes: on_top && closes,
                on_top,
                focused,
                let_go: lost,
            };
            // A list hangs inside the window it is of, and inside the window's shadow.
            combo::set_popup_bounds(&ctx, outer.shrink(SHADOW_WIDTH));
            let dragged = draw(self, ui, &within);
            if on_top {
                if dragged {
                    ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                }
            } else {
                self.windows.escape |= escaped;
                let over = egui::Id::unique("crossfx.window.blocked");
                ui.interact(ui.max_rect(), over, egui::Sense::click_and_drag());
            }
            self.hand.note(&ctx);
        });
        if self.windows.refused {
            ctx.request_repaint();
            return Drawn::Inside;
        }
        combo::set_popup_bounds(ctx, self.lists_hang_in);
        // It has the size of its builder by now. One that grew while it was minimised is seen to
        // here once it is back.
        if size.y > window.height
            && let Some(system) = &mut self.windows.system
        {
            system.keep_in_sight(id);
        }
        window.height = size.y;
        self.windows.drawn.push(window);
        Drawn::InWindow
    }

    /// Every dialog of this frame has been drawn: see to who is over whom and has the focus.
    ///
    /// The windows that were not drawn again are still there, and go once the main window's frame
    /// is over.
    pub fn settle_windows(&mut self, ui: &egui::Ui) {
        let windows = &mut self.windows;
        let Some(system) = &mut windows.system else {
            return;
        };
        let gone = std::mem::replace(&mut windows.standing, std::mem::take(&mut windows.drawn));
        let mut under = ViewportId::ROOT;
        for window in &mut windows.standing {
            if window.owner != Some(under) {
                system.set_owner(window.id, under);
                window.owner = Some(under);
            }
            under = window.id;
        }
        if !gone.is_empty() {
            // To the top one of those the user sees, or to the main window. One shown in this frame
            // is not seen before the frame is over.
            let frame = ui.ctx().cumulative_frame_nr();
            let mut seen = windows.standing.iter().rev();
            let next = (seen.find(|window| window.shown.is_some_and(|shown| shown < frame)))
                .map_or(ViewportId::ROOT, |window| window.id);
            let gone: Vec<_> = gone.iter().map(|window| window.id).collect();
            system.hand_on(&gone, next);
            for id in gone {
                system.forget(id);
            }
        }

        let Some((top, lower)) = windows.standing.split_last() else {
            windows.escape = false;
            windows.handed = false;
            return;
        };
        // The focus is the top one's. A press on the main window's title bar is let finish first:
        // it moves the window, minimises it or hides it.
        let (focused, pressed) = ui.input(|input| {
            let is = |id| (input.raw.viewports.get(&id)).is_some_and(|i| i.focused == Some(true));
            let lower = lower.iter().any(|window| is(window.id));
            (is(ViewportId::ROOT) || lower, input.pointer.any_down())
        });
        if !focused {
            windows.handed = false;
        } else if !windows.handed
            && !pressed
            && !self.minimised
            // One that is only now being shown takes the focus by itself.
            && top.shown.is_some_and(|shown| shown < ui.ctx().cumulative_frame_nr())
        {
            windows.handed = true;
            system.focus(top.id);
        }
    }
}

impl OwnWindows {
    /// A window for `pane`, which does not take the focus when another is to stand over it.
    fn new_window(&mut self, pane: Pane, height: f32, covered: bool) -> OwnWindow {
        self.made += 1;
        let made_as = format!("{} {}-{}", identity::PRODUCT, std::process::id(), self.made);
        OwnWindow {
            pane,
            id: ViewportId::from_hash_of(&made_as),
            made_as,
            active: !covered && self.is_program_active() != Some(false),
            adopted: None,
            shown: None,
            scale: None,
            height,
            owner: None,
        }
    }
}

/// The system of the main window eframe has just made; `None` where there is none here.
pub fn system(main: &eframe::CreationContext<'_>) -> Option<Box<dyn System>> {
    #[cfg(windows)]
    return Some(Box::new(Win32 {
        main: crossfx_app::win::dialog::Window::of(main.winit_window()?)?,
        windows: Vec::new(),
    }));
    #[cfg(not(windows))]
    {
        let _ = main;
        None
    }
}

/// Windows, by way of `crossfx_app::win::dialog`.
#[cfg(windows)]
struct Win32 {
    main: crossfx_app::win::dialog::Window,
    windows: Vec<(ViewportId, crossfx_app::win::dialog::Window)>,
}

#[cfg(windows)]
impl Win32 {
    fn window(&self, id: ViewportId) -> Option<crossfx_app::win::dialog::Window> {
        if id == ViewportId::ROOT {
            return Some(self.main);
        }
        let mut windows = self.windows.iter();
        windows.find(|(of, _)| *of == id).map(|&(_, window)| window)
    }
}

#[cfg(windows)]
impl System for Win32 {
    fn can_open(&mut self) -> bool {
        crossfx_app::win::dialog::can_open(self.main)
    }

    fn adopt(&mut self, id: ViewportId, title: &str, over: ViewportId) -> bool {
        let over = self.window(over).unwrap_or(self.main);
        let window = crossfx_app::win::dialog::adopt(title, over);
        self.windows.extend(window.map(|window| (id, window)));
        window.is_some()
    }

    fn set_owner(&mut self, id: ViewportId, owner: ViewportId) {
        if let (Some(window), Some(owner)) = (self.window(id), self.window(owner)) {
            crossfx_app::win::dialog::set_owner(window, owner);
        }
    }

    fn keep_in_sight(&mut self, id: ViewportId) {
        if let Some(window) = self.window(id) {
            crossfx_app::win::dialog::keep_in_sight(window);
        }
    }

    fn focus(&mut self, id: ViewportId) -> bool {
        self.window(id).is_some_and(crossfx_app::win::dialog::focus)
    }

    fn hand_on(&mut self, gone: &[ViewportId], next: ViewportId) {
        let gone: Vec<_> = gone.iter().filter_map(|&id| self.window(id)).collect();
        if let Some(next) = self.window(next) {
            crossfx_app::win::dialog::hand_on(&gone, next);
        }
    }

    fn forget(&mut self, id: ViewportId) {
        self.windows.retain(|(of, _)| *of != id);
    }

    fn is_program_active(&self) -> bool {
        crossfx_app::win::dialog::is_program_active()
    }
}

#[cfg(test)]
mod dialogs;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Confirm, Runtime, test_windows::Windows};
    use crossfx_core::{ThemeMode, ViewMode};
    use crossfx_ui::{Palette, dialogs::message::WINDOW_SIZE, theme};
    use egui::{Event, Key, Pos2, Vec2, pos2, vec2};

    const ROOT: ViewportId = ViewportId::ROOT;

    /// A shell whose dialogs have windows of `windows`.
    pub(super) fn shell<'a>(rt: &'a mut Runtime, windows: &Windows) -> Shell<'a> {
        let palette = Palette::new(ThemeMode::Dark);
        theme::apply(&windows.ctx, palette);
        let mut shell = Shell::new(rt, palette);
        shell.own_frame = false;
        shell.windows = OwnWindows::new(windows.system());
        shell
    }

    /// Run `test` on such a shell, whose window has been up for a frame.
    fn with_shell(test: impl FnOnce(&mut Shell<'_>, &Windows)) {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut rt = crate::calibration_tests::runtime(dir.path(), false);
        let windows = Windows::new(crossfx_ui::window_size(rt.app.state.view));
        let mut shell = shell(&mut rt, &windows);
        windows.frame(&mut shell);
        test(&mut shell, &windows);
    }

    /// Ask a question and have its window come up with the focus, as Windows gives it.
    fn ask(shell: &mut Shell<'_>, windows: &Windows) -> ViewportId {
        ask_this(shell, windows, Confirm::ResetPresets)
    }

    fn ask_this(shell: &mut Shell<'_>, windows: &Windows, question: Confirm) -> ViewportId {
        shell.confirm = Some(question);
        windows.frame(shell);
        let id = shell.windows.window(Pane::Question).expect("its window");
        windows.focus(Some(id));
        windows.frame(shell);
        id
    }

    pub(super) fn key(key: Key) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// The wheel, turned so that what is under the pointer goes up by `points`.
    pub(super) fn wheel(points: f32) -> Event {
        Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, -points),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// The middle of the question's Yes and No, and of its ✕, in its window.
    const YES: Pos2 = pos2(155.0, 171.0);
    const NO: Pos2 = pos2(295.0, 171.0);

    #[test]
    fn a_question_comes_up_after_the_main_window_and_once_in_a_window_of_its_size() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut rt = crate::calibration_tests::runtime(dir.path(), false);
        rt.app.state.view = ViewMode::Lite;
        let main = crossfx_ui::window_size(ViewMode::Lite);
        let windows = Windows::new(main);
        let mut shell = shell(&mut rt, &windows);
        shell.confirm = Some(Confirm::ResetPresets);
        windows.frame(&mut shell);
        assert!(windows.children().is_empty(), "the main window comes first");
        windows.frame(&mut shell);
        let [id] = windows.children()[..] else {
            panic!("one window");
        };
        let window = windows.window(id).expect("there");
        assert!(window.visible);
        assert_eq!(window.pixels, WINDOW_SIZE);
        assert_eq!((window.owner, window.parent), (Some(ROOT), ROOT));
        let builder = &window.builder;
        assert_eq!(builder.visible, Some(false), "hidden until it is in place");
        assert_eq!(builder.taskbar, Some(false));
        assert_eq!(builder.decorations, Some(false));
        assert_eq!(builder.resizable, Some(false));
        assert!(builder.position.is_none() && builder.max_inner_size.is_none());
        let commands = windows.take_commands(id);
        let title = |command: &&ViewportCommand| matches!(command, ViewportCommand::Title(_));
        assert_eq!(
            commands.iter().find(title),
            Some(&ViewportCommand::Title("CrossFX".to_owned()))
        );
        for _ in 0..3 {
            windows.frame(&mut shell);
        }
        assert!(
            !windows
                .take_commands(id)
                .contains(&ViewportCommand::Visible(true))
        );
        assert_eq!(windows.created(), [id]);
        assert_eq!(
            windows.window(ROOT).expect("there").pixels,
            main,
            "it grows for none"
        );
        assert!(shell.confirm.is_some());
    }

    #[test]
    fn each_way_out_of_a_question_answers_it_once_and_takes_its_window_away() {
        each_way_out(false);
    }

    /// egui runs a frame's ui again when something in it asks, without the input the second time.
    #[test]
    fn a_question_is_answered_in_a_frame_drawn_twice_too() {
        each_way_out(true);
    }

    fn each_way_out(twice: bool) {
        with_shell(|shell, windows| {
            if twice {
                draw_twice(windows, true);
            }
            type Out<'a> = &'a dyn Fn(&mut Shell<'_>, ViewportId);
            let ways: [(&str, Out<'_>); 6] = [
                ("Yes", &|shell, id| windows.click(shell, id, YES)),
                ("No", &|shell, id| windows.click(shell, id, NO)),
                ("✕", &|shell, id| {
                    let outer = egui::Rect::from_min_size(Pos2::ZERO, WINDOW_SIZE);
                    let bar = crossfx_ui::dialogs::title_bar_rect(outer);
                    let close = crossfx_ui::dialogs::close_button_rect(bar);
                    windows.click(shell, id, close.center());
                }),
                ("Escape", &|_, id| windows.give(id, [key(Key::Escape)])),
                ("Escape in the main window", &|_, _| {
                    windows.give(ROOT, [key(Key::Escape)]);
                }),
                ("Alt+F4", &|_, id| windows.close(id)),
            ];
            for (way, out) in ways {
                // Its answer is kept in the settings, Yes and anything else.
                let id = ask_this(shell, windows, Confirm::UpdateCheck);
                // One more is waiting: an answer given twice would be its answer too.
                shell.pending_confirms.push_back(Confirm::RemoveDriver);
                out(shell, id);
                windows.frame(shell);
                assert_eq!(shell.confirm, Some(Confirm::RemoveDriver), "{way}");
                let answered = shell.rt.app.settings_state().settings.update_check;
                assert_eq!(answered, Some(way == "Yes"), "{way}");
                shell.confirm = None;
                windows.frame(shell);
                windows.frame(shell);
                assert!(windows.children().is_empty(), "{way}");
            }
        });
    }

    #[test]
    fn under_a_question_the_main_window_can_be_moved_minimised_and_hidden_and_no_more() {
        for view in [ViewMode::Pro, ViewMode::Lite] {
            with_shell(|shell, windows| {
                shell.rt.app.state.view = view;
                windows.frame(shell);
                windows.frame(shell);
                let id = ask(shell, windows);
                let chrome = crossfx_ui::views::titlebar::chrome(view);
                let size = crossfx_ui::window_size(view);
                let mut dead = vec![chrome.menu, chrome.power, chrome.flip]
                    .into_iter()
                    .map(|button| button.rect().center())
                    .collect::<Vec<_>>();
                use crossfx_ui::views::speed;
                if let Some(selector) = speed::selector_rect(&shell.rt.app.state, Pos2::ZERO) {
                    dead.extend(speed::segments(selector).map(|(_, rect)| rect.center()));
                }
                for x in 1..20 {
                    for y in [0.4, 0.55, 0.7, 0.9] {
                        dead.push(pos2(size.x * x as f32 / 20.0, size.y * y));
                    }
                }
                let before = format!("{:?}", shell.rt.app.state);
                for at in dead {
                    windows.click(shell, ROOT, at);
                    let wheel = Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Line,
                        delta: vec2(0.0, 1.0),
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Unknown,
                        modifiers: egui::Modifiers::NONE,
                    };
                    windows.give(ROOT, [wheel]);
                    windows.frame(shell);
                    assert!(!shell.menu.open, "{at:?}");
                    assert!(!egui::Popup::is_any_open(&windows.ctx), "{at:?}");
                }
                windows.give(ROOT, [key(Key::Space), Event::Text(" ".to_owned())]);
                windows.frame(shell);
                assert_eq!(format!("{:?}", shell.rt.app.state), before);

                windows.take_commands(ROOT);
                let press = |at, pressed| Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                };
                let bar = pos2(size.x / 2.0 - 60.0, 8.0);
                for event in [
                    Event::PointerMoved(bar),
                    press(bar, true),
                    Event::PointerMoved(bar + vec2(12.0, 0.0)),
                    press(bar + vec2(12.0, 0.0), false),
                ] {
                    windows.give(ROOT, [event]);
                    windows.frame(shell);
                }
                assert!(
                    windows
                        .take_commands(ROOT)
                        .contains(&ViewportCommand::StartDrag)
                );

                windows.click(shell, ROOT, chrome.minimize.rect().center());
                let minimised = ViewportCommand::Minimized(true);
                assert!(windows.take_commands(ROOT).contains(&minimised));
                windows.minimise(ROOT, false);
                windows.frame(shell);
                let main = windows.window(ROOT).expect("there");
                assert!(
                    !main.shapes.is_empty(),
                    "in sight, whatever was asked just now"
                );
                windows.frame(shell);
                assert_eq!(windows.children(), [id], "still asked");
                windows.click(shell, ROOT, chrome.close.rect().center());
                assert!(
                    windows
                        .take_commands(ROOT)
                        .contains(&ViewportCommand::Close)
                );
                windows.frame(shell);
                assert!(windows.closed());
            });
        }
    }

    #[test]
    fn a_question_that_comes_up_by_itself_closes_the_menu() {
        with_shell(|shell, windows| {
            shell.menu.toggle();
            windows.frame(shell);
            assert!(shell.menu.open);
            shell
                .pending_confirms
                .push_back(Confirm::RemoveDriverShared);
            windows.frame(shell);
            assert!(!shell.menu.open && windows.children().len() == 1);
        });
    }

    /// What waits for the view to be seen again, as the notice of an effect that works twice does,
    /// waits for the answer too: the question is over the view, whichever window it is in.
    #[test]
    fn the_view_is_covered_for_as_long_as_the_question_stands() {
        with_shell(|shell, windows| {
            assert!(!shell.rt.app.is_view_covered());
            ask(shell, windows);
            assert!(shell.windows.are_used() && shell.rt.app.is_view_covered());
            windows.give(ROOT, [key(Key::Escape)]);
            windows.frame(shell);
            windows.frame(shell);
            assert!(shell.confirm.is_none() && !shell.rt.app.is_view_covered());
        });
    }

    #[test]
    fn a_question_is_moved_by_its_title_bar() {
        with_shell(|shell, windows| {
            let id = ask(shell, windows);
            windows.take_commands(id);
            let at = pos2(200.0, 30.0);
            let press = Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            };
            for event in [
                Event::PointerMoved(at),
                press,
                Event::PointerMoved(at + vec2(12.0, 0.0)),
            ] {
                windows.give(id, [event]);
                windows.frame(shell);
            }
            assert_eq!(windows.take_commands(id), [ViewportCommand::StartDrag]);
        });
    }

    #[test]
    fn where_no_window_can_be_had_the_question_is_asked_inside_the_main_one() {
        with_shell(|shell, windows| {
            windows.opens.set(false);
            shell.confirm = Some(Confirm::ResetPresets);
            windows.frame(shell);
            assert!(!shell.windows.are_used());
            // Whatever becomes of the next: one there and one here would not know of each other.
            windows.opens.set(true);
            windows.frame(shell);
            assert!(windows.children().is_empty() && shell.confirm.is_some());
            windows.give(ROOT, [key(Key::Escape)]);
            windows.frame(shell);
            assert!(shell.confirm.is_none());
        });
    }

    /// Windows' frame would be round it, and nothing would keep it over the main window.
    #[test]
    fn a_window_that_is_made_and_not_found_is_never_seen_and_the_question_is_asked_inside() {
        for twice in [false, true] {
            with_shell(|shell, windows| {
                if twice {
                    draw_twice(windows, true);
                }
                windows.adopts.set(false);
                shell.confirm = Some(Confirm::ResetPresets);
                windows.frame(shell);
                for id in windows.children() {
                    assert!(!windows.window(id).expect("there").visible);
                }
                assert!(!shell.windows.are_used());
                windows.adopts.set(true);
                windows.frame(shell);
                assert!(windows.children().is_empty() && shell.confirm.is_some());
                assert_eq!(windows.created().len(), 1);
                assert_eq!(windows.asked_to_adopt.get(), 1, "twice: {twice}");
                windows.give(ROOT, [key(Key::Escape)]);
                windows.frame(shell);
                assert!(shell.confirm.is_none());
            });
        }
    }

    #[test]
    fn a_question_over_settings_is_answered_and_leaves_them_open() {
        with_shell(|shell, windows| {
            shell.open_settings();
            windows.frame(shell);
            let id = ask(shell, windows);
            windows.give(ROOT, [key(Key::Escape)]);
            windows.frame(shell);
            assert!(shell.confirm.is_none() && shell.settings.is_some());
            windows.frame(shell);
            assert!(windows.window(id).is_none());
            let settings = shell.windows.window(Pane::Settings).expect("its window");
            windows.give(settings, [key(Key::Escape)]);
            windows.frame(shell);
            assert!(shell.settings.is_none(), "the keys are its own again");
        });
    }

    /// What keeps the clicks from what is under a dialog lies in that window's own layer, and egui
    /// gives a list the wheel through it.
    #[test]
    fn under_a_question_the_wheel_does_not_scroll_settings() {
        with_shell(|shell, windows| {
            shell.open_settings();
            let settings = shell.settings.as_mut().expect("open");
            settings.tab = crossfx_ui::dialogs::SettingsTab::Appearance;
            for _ in 0..3 {
                windows.frame(shell);
            }
            let own = shell.windows.window(Pane::Settings).expect("its window");
            let texts = || {
                let shapes = windows.window(own).expect("there").shapes;
                let texts = shapes.iter().filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) => Some((text.galley.text().to_owned(), text.pos)),
                    _ => None,
                });
                texts.collect::<Vec<_>>()
            };
            let turn = |shell: &mut Shell<'_>| {
                let middle = windows.window(own).expect("there").pixels / 2.0;
                windows.give(own, [Event::PointerMoved(middle.to_pos2())]);
                windows.frame(shell);
                let before = texts();
                windows.give(own, [wheel(60.0)]);
                for _ in 0..20 {
                    windows.frame(shell);
                }
                (before, texts())
            };
            let id = ask(shell, windows);
            let (before, after) = turn(shell);
            assert_eq!(before, after);
            windows.click(shell, id, NO);
            windows.frame(shell);
            let (before, after) = turn(shell);
            assert_ne!(before, after, "there is more of it than the window shows");
        });
    }

    #[test]
    fn an_escape_that_only_the_logic_has_seen_is_not_lost() {
        with_shell(|shell, windows| {
            ask(shell, windows);
            windows.give(ROOT, [key(Key::Escape)]);
            windows.logic_only(shell);
            assert!(shell.confirm.is_some());
            windows.frame(shell);
            assert!(shell.confirm.is_none());
        });
    }

    #[test]
    fn a_window_that_opens_on_another_display_is_seen_once_it_has_its_size() {
        for twice in [false, true] {
            on_another_display(twice);
        }
    }

    /// Have egui draw every frame twice: the dialogs' alone, or the main window's too.
    pub(super) fn draw_twice(windows: &Windows, main_too: bool) {
        let again = move |ui: &mut egui::Ui| {
            if main_too || ui.ctx().viewport_id() != ROOT {
                ui.ctx().request_discard("a test");
            }
        };
        windows
            .ctx
            .on_begin_pass("twice", std::sync::Arc::new(again));
    }

    fn on_another_display(twice: bool) {
        with_shell(|shell, windows| {
            if twice {
                draw_twice(windows, false);
            }
            windows.open_at_scale(1.5);
            shell.confirm = Some(Confirm::ResetPresets);
            windows.frame(shell);
            let id = windows.children()[0];
            assert!(!windows.window(id).expect("there").visible);
            windows.frame(shell);
            let window = windows.window(id).expect("there");
            assert!(window.visible);
            assert_eq!(window.pixels, WINDOW_SIZE);
            windows.frame(shell);
            // The user takes it to that display: asked for anew, whatever Windows has made of it.
            windows.take_commands(id);
            windows.set_scale(id, 1.5);
            windows.frame(shell);
            assert_eq!(
                windows.take_commands(id),
                [ViewportCommand::InnerSize(WINDOW_SIZE)]
            );
            windows.frame(shell);
            assert_eq!(windows.take_commands(id), []);
        });
    }

    #[test]
    fn the_focus_goes_on_to_the_question_once_the_main_window_is_done_with() {
        with_shell(|shell, windows| {
            let id = ask(shell, windows);
            let focused = || windows.window(id).expect("there").focused;
            windows.focus(Some(ROOT));
            let at = pos2(400.0, 8.0);
            let button = |pressed| Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            windows.give(ROOT, [Event::PointerMoved(at), button(true)]);
            windows.frame(shell);
            assert!(!focused(), "the title bar is being held");
            windows.give(ROOT, [button(false)]);
            windows.frame(shell);
            assert!(focused());
            // To another program: nothing takes it back from there.
            windows.focus(None);
            windows.frame(shell);
            windows.frame(shell);
            assert!(!focused() && !windows.window(ROOT).expect("there").focused);
            windows.focus(Some(ROOT));
            windows.frame(shell);
            assert!(focused());
        });
    }

    #[test]
    fn a_question_raised_behind_another_program_does_not_take_the_focus() {
        with_shell(|shell, windows| {
            windows.focus(None);
            shell.confirm = Some(Confirm::ResetPresets);
            windows.frame(shell);
            let id = windows.children()[0];
            let active = || windows.window(id).expect("there").builder.active;
            assert_eq!(active(), Some(false));
            windows.focus(Some(id));
            windows.frame(shell);
            assert_eq!(active(), Some(false), "another value makes the window anew");
            assert_eq!(windows.created(), [id]);
        });
    }

    /// On Windows alone: in a Wayland session the shell does not take the system's word for it.
    #[cfg(windows)]
    #[test]
    fn a_minimised_main_window_keeps_its_question_and_gets_no_new_one() {
        with_shell(|shell, windows| {
            let id = ask(shell, windows);
            let drawn = |id| !windows.window(id).expect("kept").shapes.is_empty();
            assert!(drawn(ROOT) && drawn(id));
            windows.minimise(ROOT, true);
            windows.frame(shell);
            windows.frame(shell);
            assert!(!drawn(ROOT) && !drawn(id), "drawn for nobody");
            windows.minimise(ROOT, false);
            windows.frame(shell);
            assert!(drawn(ROOT));
            windows.frame(shell);
            assert!(drawn(id));
            assert_eq!(windows.created(), [id]);

            shell.confirm = None;
            windows.frame(shell);
            windows.minimise(ROOT, true);
            windows.frame(shell);
            shell.confirm = Some(Confirm::ResetPresets);
            windows.frame(shell);
            assert!(windows.children().is_empty());
        });
    }

    /// Two dialogs, one over the other, and nothing else of the main window.
    struct Stack<'a, 'b> {
        shell: &'a mut Shell<'b>,
        under: bool,
        over: bool,
        /// A click on either opens a list in it.
        lists: bool,
        /// What each was told and had clicked last.
        told: Vec<(Pane, Within)>,
        clicked: Vec<Pane>,
        /// Those the wheel was turned for in the last frame.
        wheeled: Vec<Pane>,
        /// Those with a list open in the last frame.
        open: Vec<Pane>,
    }

    impl<'a, 'b> Stack<'a, 'b> {
        /// The lower one alone, so far.
        fn new(shell: &'a mut Shell<'b>) -> Self {
            Self {
                shell,
                under: true,
                over: false,
                lists: false,
                told: Vec::new(),
                clicked: Vec::new(),
                wheeled: Vec::new(),
                open: Vec::new(),
            }
        }
    }

    impl eframe::App for Stack<'_, '_> {
        fn raw_input_hook(&mut self, _: &egui::Context, input: &mut egui::RawInput) {
            self.shell.windows.take_keys(input);
        }

        fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
            let ctx = ui.ctx().clone();
            self.shell.begin_windows(&ctx);
            self.told.clear();
            self.clicked.clear();
            self.wheeled.clear();
            self.open.clear();
            for (pane, there) in [(Pane::Under, self.under), (Pane::Question, self.over)] {
                if !there {
                    continue;
                }
                let size = Vec2::splat(if pane == Pane::Under { 300.0 } else { 100.0 });
                let (told, clicked) = (&mut self.told, &mut self.clicked);
                let (wheeled, lists, open) = (&mut self.wheeled, self.lists, &mut self.open);
                self.shell
                    .show_window(&ctx, pane, "a dialog", size, &mut |_, ui, within| {
                        told.push((pane, *within));
                        let id = egui::Id::unique("button");
                        let button = ui.interact(within.outer, id, egui::Sense::click());
                        if button.clicked() {
                            clicked.push(pane);
                        }
                        if ui.input(|input| input.smooth_scroll_delta() != Vec2::ZERO) {
                            wheeled.push(pane);
                        }
                        if lists {
                            egui::Popup::menu(&button).show(|ui| ui.label("a list"));
                            if egui::Popup::is_any_open(ui.ctx()) {
                                open.push(pane);
                            }
                        }
                        false
                    });
            }
            self.shell.settle_windows(ui);
        }
    }

    fn with_stack(test: impl FnOnce(&mut Stack<'_, '_>, &Windows, ViewportId, ViewportId)) {
        with_shell(|shell, windows| {
            let mut stack = Stack::new(shell);
            windows.frame(&mut stack);
            stack.over = true;
            windows.frame(&mut stack);
            let [under, over] = windows.children()[..] else {
                panic!("two windows");
            };
            assert_eq!(stack.shell.windows.top(), Some(over));
            windows.focus(Some(over));
            windows.frame(&mut stack);
            test(&mut stack, windows, under, over);
        });
    }

    #[test]
    fn a_window_whose_owner_goes_is_given_another_first() {
        with_stack(|stack, windows, under, over| {
            let owner = |id| windows.window(id).expect("there").owner;
            assert_eq!((owner(under), owner(over)), (Some(ROOT), Some(under)));
            // The windows here fail the test if one goes before what it owns.
            stack.under = false;
            windows.frame(stack);
            assert_eq!(windows.children(), [over]);
            assert_eq!(owner(over), Some(ROOT));
            // One that comes back is under it again.
            stack.under = true;
            windows.frame(stack);
            let new = windows.children()[1];
            assert_ne!(new, under);
            assert_eq!((owner(new), owner(over)), (Some(ROOT), Some(new)));
            stack.under = false;
            stack.over = false;
            windows.frame(stack);
            assert!(windows.children().is_empty());
        });
    }

    #[test]
    fn of_two_dialogs_the_top_one_alone_answers() {
        with_stack(|stack, windows, under, over| {
            let at = pos2(50.0, 50.0);
            let told = |stack: &Stack<'_, '_>| {
                let short = |(_, within): &(Pane, Within)| (within.escaped, within.closes);
                stack.told.iter().map(short).collect::<Vec<_>>()
            };
            windows.click(stack, under, at);
            assert_eq!(stack.clicked, []);
            windows.click(stack, over, at);
            assert_eq!(stack.clicked, [Pane::Question]);
            for id in [ROOT, under, over] {
                windows.give(id, [key(Key::Escape)]);
                windows.frame(stack);
                assert_eq!(told(stack), [(false, false), (true, false)]);
                windows.frame(stack);
                assert_eq!(told(stack), [(false, false), (false, false)]);
            }
            for (id, turned) in [(under, &[][..]), (over, &[Pane::Question])] {
                windows.give(id, [Event::PointerMoved(at), wheel(60.0)]);
                // egui has it go on for some frames.
                for _ in 0..3 {
                    windows.frame(stack);
                    assert_eq!(stack.wheeled, turned);
                }
            }
            windows.close(under);
            windows.frame(stack);
            assert_eq!(told(stack), [(false, false), (false, false)]);
            windows.close(over);
            windows.frame(stack);
            assert_eq!(told(stack), [(false, false), (false, true)]);
            // The focus in the lower one goes on to the top one, and the lower one answers alone.
            windows.focus(Some(under));
            windows.frame(stack);
            windows.frame(stack);
            assert!(windows.window(over).expect("there").focused);
            stack.over = false;
            windows.frame(stack);
            windows.click(stack, under, at);
            assert_eq!(stack.clicked, [Pane::Under]);
        });
    }

    #[test]
    fn a_list_closes_for_a_dialog_that_comes_over_it_and_the_top_ones_stays_open() {
        with_stack(|stack, windows, under, _| {
            let at = pos2(50.0, 50.0);
            stack.over = false;
            stack.lists = true;
            windows.frame(stack);
            windows.click(stack, under, at);
            windows.frame(stack);
            assert_eq!(stack.open, [Pane::Under]);
            stack.over = true;
            windows.frame(stack);
            windows.frame(stack);
            assert_eq!(stack.open, []);
            let over = windows.children()[1];
            windows.click(stack, over, at);
            for _ in 0..3 {
                windows.frame(stack);
                assert_eq!(stack.open, [Pane::Question]);
            }
        });
    }

    #[test]
    fn a_window_that_cannot_be_had_brings_the_others_back_into_the_main_one() {
        with_shell(|shell, windows| {
            let mut stack = Stack::new(shell);
            windows.frame(&mut stack);
            assert_eq!(windows.children().len(), 1);
            windows.opens.set(false);
            stack.over = true;
            windows.frame(&mut stack);
            windows.frame(&mut stack);
            assert!(windows.children().is_empty() && stack.told.is_empty());
        });
    }
}
