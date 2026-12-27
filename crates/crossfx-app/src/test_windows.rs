//! Windows for the tests of what CrossFX shows in windows of its own (design of 1.3.1, «Тесты»).
//!
//! egui hands a child window to its integration through
//! [`Context::set_immediate_viewport_renderer`]. [`Windows`] is that integration without a screen:
//! it keeps a [`Window`] for each, gives every one its own input, and carries out the commands sent
//! to them in the order eframe's glow integration does (0.38: `run_ui_and_paint`,
//! `render_immediate_viewport`, `handle_viewport_output`). What eframe does late is late here too:
//!
//! - a child's [`ViewportInfo`], its focus among the rest, is read anew only as that child is
//!   drawn, so the root sees it as the frame before left it;
//! - commands are carried out once the root's pass is over, the ones to a child as well, and what
//!   changed in a child's builder once that child's own pass is;
//! - with the root minimised and no other window up, only [`eframe::App::logic`] runs, and the
//!   root's input waits. So it does whatever is up when a redraw is overdue by 250 ms
//!   ([`Windows::logic_only`]);
//! - a frame in which the root is asked to close and does not refuse is the last.
//!
//! What a window manager adds is the test's to say: showing a window gives it no focus here,
//! and every window is at (0, 0). A new window starts on its parent's display unless the test says
//! otherwise ([`Windows::open_at_scale`]), as in eframe it starts where Windows puts it. What
//! CrossFX asks of Windows itself is [`Windows::system`]'s, and a window that goes before one it
//! owns is a failure, since Windows would take that one along. One that goes with the focus leaves
//! it to another program. egui's own way of doing without child
//! windows (`embed_viewports`) would not do: it adds a frame of its own, and the input stays the
//! root's.

use crate::own_windows::System;
use eframe::egui::{
    self, Context, Event, FullOutput, ImmediateViewport, Pos2, RawInput, Rect, Vec2,
    ViewportBuilder, ViewportCommand, ViewportEvent, ViewportId, ViewportInfo, epaint,
};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// One window, as the last frame left it.
#[derive(Clone)]
pub struct Window {
    pub id: ViewportId,
    /// The window it was shown from; the root is its own.
    pub parent: ViewportId,
    /// What it was last asked to be.
    pub builder: ViewportBuilder,
    /// The inner size in the display's pixels.
    pub pixels: Vec2,
    /// The scale of the display it is on.
    pub scale: f32,
    pub visible: bool,
    pub minimised: bool,
    pub focused: bool,
    /// The window it is kept over, once CrossFX has said.
    pub owner: Option<ViewportId>,
    /// The window it was put in the middle of as it was made.
    pub placed_over: Option<ViewportId>,
    /// The heights it had, in pixels, as it was to be kept in sight.
    pub kept_in_sight: Vec<f32>,
    /// Every command it was sent and every change of its builder, oldest first, until
    /// [`Windows::take_commands`].
    pub commands: Vec<ViewportCommand>,
    /// What changed in its builder and is not carried out yet.
    deferred: Vec<ViewportCommand>,
    /// What its last frame painted.
    pub shapes: Vec<epaint::ClippedShape>,
    /// How many frames it has drawn.
    pub frames: usize,
    /// What egui was last told of it.
    info: ViewportInfo,
    /// The input of its next frame.
    events: Vec<Event>,
    /// The files dropped on it before that.
    dropped: Vec<egui::DroppedFileHandle>,
}

/// A file that was dropped on a window.
#[derive(Debug)]
struct Dropped(PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|err| err.to_string())
    }
}

impl Window {
    fn new(id: ViewportId, parent: ViewportId, builder: ViewportBuilder, scale: f32) -> Self {
        Self {
            id,
            parent,
            pixels: Vec2::ZERO,
            scale,
            visible: builder.visible.unwrap_or(true),
            builder,
            minimised: false,
            focused: false,
            owner: None,
            placed_over: None,
            kept_in_sight: Vec::new(),
            commands: Vec::new(),
            deferred: Vec::new(),
            shapes: Vec::new(),
            frames: 0,
            info: ViewportInfo::default(),
            events: Vec::new(),
            dropped: Vec::new(),
        }
    }
}

/// The windows there are, the root first and then in the order they were created.
struct Desk {
    windows: Vec<Window>,
    created: Vec<ViewportId>,
    time: f64,
    /// The root went: `run_native` returns.
    closed: bool,
    /// The scale of the display new windows open on, if not their parent's.
    new_scale: Option<f32>,
    /// How long the last frame leaves until the next, if nothing happens before.
    next_frame: Duration,
}

/// CrossFX's own part of Windows, on a [`Desk`].
struct FakeSystem {
    desk: Rc<RefCell<Desk>>,
    opens: Rc<Cell<bool>>,
    adopts: Rc<Cell<bool>>,
    asked_to_adopt: Rc<Cell<usize>>,
    locked: Rc<Cell<bool>>,
}

impl System for FakeSystem {
    fn can_open(&mut self) -> bool {
        self.opens.get()
    }

    fn adopt(&mut self, id: ViewportId, title: &str, over: ViewportId) -> bool {
        self.asked_to_adopt.set(self.asked_to_adopt.get() + 1);
        if !self.adopts.get() {
            return false;
        }
        let mut desk = self.desk.borrow_mut();
        let called = |window: &&Window| window.builder.title.as_deref() == Some(title);
        assert_eq!(desk.windows.iter().filter(called).count(), 1, "{title}");
        let main = desk.window(ViewportId::ROOT);
        assert!(!main.minimised, "there is no place over it");
        assert!(desk.window(over).visible || over == ViewportId::ROOT);
        let scale = desk.window(over).scale;
        let window = desk.window(id);
        assert_eq!(window.builder.title.as_deref(), Some(title));
        assert!(!window.visible, "it was seen where Windows had put it");
        window.pixels = (window.pixels * scale / window.scale).round();
        window.scale = scale;
        window.placed_over = Some(over);
        true
    }

    fn set_owner(&mut self, id: ViewportId, owner: ViewportId) {
        self.desk.borrow_mut().window(id).owner = Some(owner);
    }

    fn keep_in_sight(&mut self, id: ViewportId) {
        let mut desk = self.desk.borrow_mut();
        let window = desk.window(id);
        window.kept_in_sight.push(window.pixels.y);
    }

    fn focus(&mut self, id: ViewportId) -> bool {
        let held = self.locked.get() && !self.is_program_active();
        let mut desk = self.desk.borrow_mut();
        assert!(desk.window(id).visible, "Windows gives it no focus");
        if !held {
            desk.focus(Some(id));
        }
        !held
    }

    fn hand_on(&mut self, gone: &[ViewportId], next: ViewportId) {
        let mut desk = self.desk.borrow_mut();
        if gone.iter().any(|&id| desk.window(id).focused) {
            assert!(desk.window(next).visible, "Windows gives it no focus");
            desk.focus(Some(next));
        }
    }

    fn forget(&mut self, _: ViewportId) {}

    fn is_program_active(&self) -> bool {
        self.desk
            .borrow()
            .windows
            .iter()
            .any(|window| window.focused)
    }
}

/// The integration: see the module docs.
pub struct Windows {
    pub ctx: Context,
    /// Whether one more window can be had.
    pub opens: Rc<Cell<bool>>,
    /// Whether one that was made is found.
    pub adopts: Rc<Cell<bool>>,
    /// How often CrossFX has looked for one.
    pub asked_to_adopt: Rc<Cell<usize>>,
    /// Whether Windows leaves the focus to another program that has it, for all CrossFX asks. What
    /// winit does for [`ViewportCommand::Focus`] gets round that.
    pub locked: Rc<Cell<bool>>,
    desk: Rc<RefCell<Desk>>,
}

impl Windows {
    /// A root window of `size`, in points, on a display of scale 1, with the focus. It serves this
    /// thread's contexts from now on, in place of any made before.
    pub fn new(size: Vec2) -> Self {
        let ctx = Context::default();
        ctx.set_fonts(crossfx_ui::theme::font_definitions());
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        ctx.set_embed_viewports(false);
        let mut root = Window::new(
            ViewportId::ROOT,
            ViewportId::ROOT,
            ViewportBuilder::default(),
            1.0,
        );
        root.pixels = size;
        root.focused = true;
        let desk = Rc::new(RefCell::new(Desk {
            windows: vec![root],
            created: Vec::new(),
            time: 0.0,
            closed: false,
            new_scale: None,
            next_frame: Duration::ZERO,
        }));
        let shown = Rc::clone(&desk);
        Context::set_immediate_viewport_renderer(move |ctx, viewport| {
            show_child(ctx, &shown, viewport);
        });
        Self {
            ctx,
            opens: Rc::new(Cell::new(true)),
            adopts: Rc::new(Cell::new(true)),
            asked_to_adopt: Rc::default(),
            locked: Rc::default(),
            desk,
        }
    }

    /// What CrossFX is to take for Windows to have its dialogs in windows here.
    pub fn system(&self) -> Box<dyn System> {
        Box::new(FakeSystem {
            desk: Rc::clone(&self.desk),
            opens: Rc::clone(&self.opens),
            adopts: Rc::clone(&self.adopts),
            asked_to_adopt: Rc::clone(&self.asked_to_adopt),
            locked: Rc::clone(&self.locked),
        })
    }

    /// Windows opens the next windows on a display of scale `scale`.
    pub fn open_at_scale(&self, scale: f32) {
        self.desk.borrow_mut().new_scale = Some(scale);
    }

    /// One frame of the program: `app`'s logic and the root's ui, and in it every child it shows.
    pub fn frame(&self, app: &mut dyn eframe::App) {
        let up = |window: &Window| window.info.minimized != Some(true);
        let (mut input, shows) = {
            let mut desk = self.desk.borrow_mut();
            let input = desk.begin(&self.ctx);
            (input, desk.windows.iter().any(up))
        };
        if !shows {
            return self.logic_alone(app, input);
        }
        let mut frame = eframe::Frame::_new_kittest();
        app.raw_input_hook(&self.ctx, &mut input);
        let closes = input.viewport().close_requested();
        let output = self.ctx.run_ui(input, |ui| {
            app.logic(ui.ctx(), &mut frame);
            app.ui(ui, &mut frame);
        });
        let mut desk = self.desk.borrow_mut();
        let commands = &output.viewport_output[&ViewportId::ROOT].commands;
        desk.closed = closes && !commands.contains(&ViewportCommand::CancelClose);
        desk.finish(&self.ctx, ViewportId::ROOT, output);
    }

    /// A frame whose redraw is overdue by more than 250 ms: `app`'s logic, and no window drawn.
    pub fn logic_only(&self, app: &mut dyn eframe::App) {
        let input = self.desk.borrow_mut().begin(&self.ctx);
        self.logic_alone(app, input);
    }

    /// `update_logic_only`.
    fn logic_alone(&self, app: &mut dyn eframe::App, mut input: RawInput) {
        let mut frame = eframe::Frame::_new_kittest();
        app.raw_input_hook(&self.ctx, &mut input);
        let closes = input.viewport().close_requested();
        let output = self.ctx.run_logic(&input, |ctx| app.logic(ctx, &mut frame));
        let mut desk = self.desk.borrow_mut();
        let root = desk.window(ViewportId::ROOT);
        root.events = input.events;
        root.info.events.clear();
        let refused = output
            .viewport_commands
            .get(&ViewportId::ROOT)
            .is_some_and(|commands| commands.contains(&ViewportCommand::CancelClose));
        desk.closed = closes && !refused;
        for (id, commands) in output.viewport_commands {
            desk.carry_out(&self.ctx, id, commands);
        }
    }

    /// Whether the root has gone, and every window with it.
    pub fn closed(&self) -> bool {
        self.desk.borrow().closed
    }

    /// Give `id` alone `events`, for its next frame.
    pub fn give(&self, id: ViewportId, events: impl IntoIterator<Item = Event>) {
        self.desk.borrow_mut().window(id).events.extend(events);
    }

    /// Drop the file `path` on `id`, for its next frame.
    pub fn drop_file(&self, id: ViewportId, path: &Path) {
        let file = Arc::new(Dropped(path.to_owned()));
        self.desk.borrow_mut().window(id).dropped.push(file);
    }

    /// How long the last frame leaves until the next, if nothing happens before: what any window
    /// has asked for.
    pub fn next_frame(&self) -> Duration {
        self.desk.borrow().next_frame
    }

    /// Move to `at` in `id`, press and let go, a frame of `app` for each; `at` is in that window's
    /// own points.
    pub fn click(&self, app: &mut dyn eframe::App, id: ViewportId, at: Pos2) {
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        for event in [
            Event::PointerMoved(at),
            Event::PointerMoved(at),
            button(true),
            button(false),
        ] {
            // The click may have closed the window it is in.
            if self.window(id).is_some() {
                self.give(id, [event]);
            }
            self.frame(app);
        }
    }

    /// The user turns to `id`, or with `None` to another program.
    pub fn focus(&self, id: Option<ViewportId>) {
        self.desk.borrow_mut().focus(id);
    }

    /// The system asks `id` to close: Alt+F4, the taskbar.
    pub fn close(&self, id: ViewportId) {
        let mut desk = self.desk.borrow_mut();
        desk.window(id).info.events.push(ViewportEvent::Close);
    }

    /// The user minimises `id`, or brings it back.
    pub fn minimise(&self, id: ViewportId, minimised: bool) {
        self.desk.borrow_mut().window(id).minimised = minimised;
    }

    /// `id` goes to a display of scale `scale`; Windows scales the window with it.
    pub fn set_scale(&self, id: ViewportId, scale: f32) {
        let mut desk = self.desk.borrow_mut();
        let window = desk.window(id);
        window.pixels = (window.pixels * scale / window.scale).round();
        window.scale = scale;
    }

    /// The child windows there are, in the order they were created.
    pub fn children(&self) -> Vec<ViewportId> {
        let desk = self.desk.borrow();
        desk.windows[1..].iter().map(|window| window.id).collect()
    }

    /// Every creation of a child window so far; one created anew is there twice.
    pub fn created(&self) -> Vec<ViewportId> {
        self.desk.borrow().created.clone()
    }

    /// `id` as it is now, if there is such a window.
    pub fn window(&self, id: ViewportId) -> Option<Window> {
        let desk = self.desk.borrow();
        desk.windows.iter().find(|window| window.id == id).cloned()
    }

    /// The commands `id` was sent since this was last asked.
    pub fn take_commands(&self, id: ViewportId) -> Vec<ViewportCommand> {
        std::mem::take(&mut self.desk.borrow_mut().window(id).commands)
    }
}

/// `render_immediate_viewport`. The desk is not borrowed while the ui runs: it may show another.
fn show_child(ctx: &Context, desk: &RefCell<Desk>, viewport: ImmediateViewport<'_>) {
    let ImmediateViewport {
        ids,
        builder,
        mut viewport_ui_cb,
    } = viewport;
    let input = {
        let mut desk = desk.borrow_mut();
        desk.create_or_change(ctx, ids.this, ids.parent, builder);
        desk.input(ctx, ids.this)
    };
    let output = ctx.run_ui(input, |ui| viewport_ui_cb(ui));
    desk.borrow_mut().finish(ctx, ids.this, output);
}

impl Desk {
    /// The root's input for a new frame.
    fn begin(&mut self, ctx: &Context) -> RawInput {
        assert!(!self.closed, "the program's window has gone");
        self.time += 1.0 / 60.0;
        self.input(ctx, ViewportId::ROOT)
    }

    fn window(&mut self, id: ViewportId) -> &mut Window {
        self.windows
            .iter_mut()
            .find(|window| window.id == id)
            .unwrap_or_else(|| panic!("there is no window {id:?}"))
    }

    fn create_or_change(
        &mut self,
        ctx: &Context,
        id: ViewportId,
        parent: ViewportId,
        builder: ViewportBuilder,
    ) {
        if let Some(window) = self.windows.iter_mut().find(|window| window.id == id) {
            window.parent = parent;
            let (changes, anew) = window.builder.patch(builder.clone());
            if !anew {
                window.deferred.extend(changes);
                return;
            }
            self.windows.retain(|window| window.id != id);
        }
        let scale = self.new_scale.unwrap_or(self.window(parent).scale);
        let mut window = Window::new(id, parent, builder, scale);
        let size = window.builder.inner_size.unwrap_or(Vec2::splat(800.0));
        window.pixels = (size * ctx.zoom_factor() * scale).round();
        self.windows.push(window);
        self.created.push(id);
    }

    /// `update_viewport_info` and `take_egui_input`.
    fn input(&mut self, ctx: &Context, id: ViewportId) -> RawInput {
        let time = self.time;
        let window = self.window(id);
        // A minimised window has no size on Windows.
        let rect = (!window.minimised).then(|| {
            let points = window.pixels / (window.scale * ctx.zoom_factor());
            Rect::from_min_size(Pos2::ZERO, points)
        });
        let info = &mut window.info;
        info.parent = Some(window.parent);
        info.title = window.builder.title.clone();
        info.native_pixels_per_point = Some(window.scale);
        info.inner_rect = rect;
        info.outer_rect = rect;
        info.minimized = Some(window.minimised);
        info.focused = Some(window.focused);
        let input = RawInput {
            viewport_id: id,
            screen_rect: rect,
            time: Some(time),
            focused: window.focused,
            events: std::mem::take(&mut window.events),
            dropped_files: std::mem::take(&mut window.dropped),
            ..RawInput::default()
        };
        RawInput {
            viewports: self
                .windows
                .iter()
                .map(|window| (window.id, window.info.clone()))
                .collect(),
            ..input
        }
    }

    fn finish(&mut self, ctx: &Context, id: ViewportId, mut output: FullOutput) {
        let window = self.window(id);
        window.info.events.clear();
        window.frames += 1;
        window.shapes = std::mem::take(&mut output.shapes);
        let left = std::mem::take(&mut output.viewport_output);
        if id == ViewportId::ROOT {
            let delays = left.values().map(|viewport| viewport.repaint_delay);
            self.next_frame = delays.min().unwrap_or(Duration::MAX);
        }
        output.drop_without_applying_deltas();
        let goes = |window: &Window| !left.contains_key(&window.id);
        if self.windows.iter().any(|it| it.focused && goes(it)) {
            // Windows may turn to another program, whatever the window was over (`win::dialog`).
            self.focus(None);
        }
        self.windows.retain(|window| !goes(window));
        for window in &self.windows {
            assert!(
                window.owner.is_none_or(|owner| left.contains_key(&owner)),
                "Windows destroys {:?} with the window it is over, and eframe panics",
                window.id
            );
        }
        for id in left.keys() {
            assert!(
                self.windows.iter().any(|window| window.id == *id),
                "{id:?} was sent a command or a repaint before it was shown: eframe would open a \
                 blank window for it"
            );
        }
        for (id, viewport) in left {
            self.carry_out(ctx, id, viewport.commands);
        }
    }

    /// `process_viewport_commands`: those that change what is kept here; the rest is only noted.
    fn carry_out(&mut self, ctx: &Context, id: ViewportId, commands: Vec<ViewportCommand>) {
        let changed = std::mem::take(&mut self.window(id).deferred);
        for command in changed.into_iter().chain(commands) {
            let window = self.window(id);
            // winit drops the request for a window that is hidden or minimised.
            if command == ViewportCommand::Focus && window.visible && !window.minimised {
                self.focus(Some(id));
            }
            let window = self.window(id);
            match &command {
                ViewportCommand::Visible(visible) => window.visible = *visible,
                ViewportCommand::Minimized(minimised) => {
                    window.minimised = *minimised;
                    window.info.minimized = Some(*minimised);
                }
                ViewportCommand::InnerSize(size) => {
                    window.pixels = (*size * ctx.zoom_factor() * window.scale).round();
                }
                ViewportCommand::Close => window.info.events.push(ViewportEvent::Close),
                _ => {}
            }
            window.commands.push(command);
        }
    }

    fn focus(&mut self, id: Option<ViewportId>) {
        for window in &mut self.windows {
            let focused = Some(window.id) == id;
            if focused != window.focused {
                window.focused = focused;
                window.events.push(Event::WindowFocused(focused));
            }
        }
    }
}

mod tests {
    use super::*;
    use egui::{Key, Ui, ViewportClass, vec2};

    /// A program that draws with a closure.
    struct Drawn<F>(F);

    impl<F: FnMut(&mut Ui)> eframe::App for Drawn<F> {
        fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
            (self.0)(ui);
        }
    }

    const ROOT: ViewportId = ViewportId::ROOT;
    const SIZE: Vec2 = vec2(400.0, 300.0);

    fn key(key: Key) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn child(name: &str) -> (ViewportId, ViewportBuilder) {
        let builder = ViewportBuilder::default().with_title(name);
        (ViewportId::from_hash_of(name), builder)
    }

    #[test]
    fn each_window_has_the_input_it_was_given_and_no_other() {
        let windows = Windows::new(SIZE);
        let (first, first_builder) = child("first");
        let (second, second_builder) = child("second");
        let mut seen: Vec<(ViewportId, Key)> = Vec::new();
        let mut clicked = [0; 3];
        let mut app = Drawn(|ui: &mut Ui| {
            let mut draw = |ui: &mut Ui, n: usize| {
                let id = ui.ctx().viewport_id();
                seen.extend(ui.input(|input| {
                    input.events.iter().find_map(|event| match event {
                        Event::Key { key, .. } => Some((id, *key)),
                        _ => None,
                    })
                }));
                let button = Rect::from_min_size(Pos2::ZERO, vec2(50.0, 50.0));
                let button = ui.interact(button, egui::Id::unique("button"), egui::Sense::click());
                clicked[n] += usize::from(button.clicked());
            };
            draw(ui, 0);
            let ctx = ui.ctx().clone();
            for (n, id, builder) in [(1, first, &first_builder), (2, second, &second_builder)] {
                ctx.show_viewport_immediate(id, builder.clone(), |ui, class| {
                    assert!(class == ViewportClass::Immediate, "not embedded");
                    draw(ui, n);
                });
            }
        });
        windows.frame(&mut app);
        windows.give(second, [key(Key::Escape)]);
        windows.give(ROOT, [key(Key::Space)]);
        windows.frame(&mut app);
        windows.frame(&mut app);
        windows.click(&mut app, first, Pos2::new(10.0, 10.0));
        assert_eq!(seen, [(ROOT, Key::Space), (second, Key::Escape)]);
        assert_eq!(clicked, [0, 1, 0]);
    }

    #[test]
    fn a_window_is_what_its_builder_and_its_commands_make_it_until_it_is_shown_no_more() {
        let windows = Windows::new(SIZE);
        let (id, builder) = child("dialog");
        let (inner, inner_builder) = child("over it");
        let open = std::cell::Cell::new(true);
        let size = std::cell::Cell::new(vec2(100.0, 50.0));
        let sent = RefCell::new(vec![ViewportCommand::Visible(true)]);
        let mut app = Drawn(|ui: &mut Ui| {
            if !open.get() {
                return;
            }
            let builder = builder
                .clone()
                .with_visible(false)
                .with_inner_size(size.get());
            ui.ctx().show_viewport_immediate(id, builder, |ui, _| {
                for command in sent.take() {
                    ui.ctx().send_viewport_cmd(command);
                }
                ui.painter()
                    .rect_filled(ui.max_rect(), 0.0, egui::Color32::RED);
                ui.ctx()
                    .show_viewport_immediate(inner, inner_builder.clone(), |_, _| {});
            });
        });
        windows.set_scale(ROOT, 1.5);
        windows.frame(&mut app);
        assert_eq!(windows.children(), [id, inner]);
        let window = windows.window(id).expect("shown");
        assert_eq!((window.parent, window.frames), (ROOT, 1));
        assert_eq!(window.builder.title.as_deref(), Some("dialog"));
        assert_eq!(window.pixels, vec2(150.0, 75.0));
        assert!(window.visible, "by the command, not by the builder");
        assert_eq!(window.shapes.len(), 1);
        assert_eq!(windows.window(inner).expect("shown").parent, id);
        let theme = ViewportCommand::SetTheme(egui::SystemTheme::SystemDefault);
        assert_eq!(
            windows.take_commands(id),
            [ViewportCommand::Visible(true), theme],
            "egui tells every new window its theme"
        );

        // A new size in the builder is a command, and no new window.
        size.set(vec2(200.0, 50.0));
        windows.frame(&mut app);
        assert_eq!(windows.window(id).expect("shown").pixels.x, 300.0);
        assert_eq!(
            windows.take_commands(id),
            [ViewportCommand::InnerSize(size.get())]
        );
        windows.set_scale(id, 1.0);
        assert_eq!(windows.window(id).expect("shown").pixels.x, 200.0);
        assert_eq!(windows.created(), [id, inner]);

        // egui itself keeps a window shown from another one a frame longer than that one.
        open.set(false);
        windows.frame(&mut app);
        assert_eq!(windows.children(), [inner]);
        windows.frame(&mut app);
        assert!(windows.children().is_empty());
        open.set(true);
        windows.frame(&mut app);
        assert_eq!(windows.created(), [id, inner, id, inner]);
    }

    #[test]
    fn a_child_of_a_new_size_is_drawn_once_more_at_the_old_one() {
        let windows = Windows::new(SIZE);
        let (id, builder) = child("dialog");
        let size = std::cell::Cell::new(vec2(100.0, 50.0));
        let mut drawn = Vec::new();
        let mut app = Drawn(|ui: &mut Ui| {
            let builder = builder.clone().with_inner_size(size.get());
            (ui.ctx()).show_viewport_immediate(id, builder, |ui, _| {
                drawn.push(ui.input(|input| input.viewport_rect().width()));
            });
        });
        windows.frame(&mut app);
        size.set(vec2(200.0, 50.0));
        windows.frame(&mut app);
        windows.frame(&mut app);
        assert_eq!(drawn, [100.0, 100.0, 200.0]);
    }

    #[test]
    fn the_frame_that_closes_the_root_is_the_last_unless_it_refuses() {
        #[derive(Default)]
        struct Closing {
            refuses: bool,
            frames: usize,
        }
        impl eframe::App for Closing {
            fn logic(&mut self, ctx: &Context, _: &mut eframe::Frame) {
                self.frames += 1;
                if self.refuses && ctx.input(|input| input.viewport().close_requested()) {
                    ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                }
            }
            fn ui(&mut self, _: &mut Ui, _: &mut eframe::Frame) {}
        }
        for minimised in [false, true] {
            let windows = Windows::new(SIZE);
            let mut app = Closing {
                refuses: true,
                frames: 0,
            };
            windows.frame(&mut app);
            windows.minimise(ROOT, minimised);
            windows.frame(&mut app);
            windows.close(ROOT);
            windows.frame(&mut app);
            assert!(!windows.closed(), "refused");
            app.refuses = false;
            windows.ctx.send_viewport_cmd(ViewportCommand::Close);
            windows.frame(&mut app);
            assert!(!windows.closed(), "asked to at the end of a frame");
            windows.frame(&mut app);
            assert!(windows.closed(), "minimised: {minimised}");
            assert_eq!(app.frames, 5);
        }
    }

    #[test]
    #[should_panic(expected = "eframe would open a blank window for it")]
    fn a_command_to_a_window_not_shown_yet_is_no_small_thing() {
        let windows = Windows::new(SIZE);
        let (first, first_builder) = child("first");
        let (second, second_builder) = child("second");
        windows.frame(&mut Drawn(|ui: &mut Ui| {
            let ctx = ui.ctx();
            ctx.send_viewport_cmd_to(second, ViewportCommand::Focus);
            ctx.show_viewport_immediate(first, first_builder.clone(), |_, _| {});
            ctx.show_viewport_immediate(second, second_builder.clone(), |_, _| {});
        }));
    }

    #[test]
    fn a_hidden_window_gets_no_focus_however_it_is_asked() {
        let windows = Windows::new(SIZE);
        let (id, builder) = child("dialog");
        let sent = RefCell::new(vec![ViewportCommand::Focus, ViewportCommand::Visible(true)]);
        let mut app = Drawn(|ui: &mut Ui| {
            let builder = builder.clone().with_visible(false);
            ui.ctx().show_viewport_immediate(id, builder, |ui, _| {
                for command in sent.take() {
                    ui.ctx().send_viewport_cmd(command);
                }
            });
        });
        windows.frame(&mut app);
        assert!(!windows.window(id).expect("shown").focused);
        sent.replace(vec![ViewportCommand::Focus]);
        windows.frame(&mut app);
        assert!(windows.window(id).expect("shown").focused);
    }

    #[test]
    fn the_root_hears_of_a_childs_focus_a_frame_late_and_a_close_is_asked_once() {
        let windows = Windows::new(SIZE);
        let (id, builder) = child("dialog");
        let mut root_saw = Vec::new();
        let mut asked_to_close = Vec::new();
        let mut app = Drawn(|ui: &mut Ui| {
            let ctx = ui.ctx().clone();
            let focused = |id| ctx.input(|input| input.raw.viewports[&id].focused);
            if ctx.input(|input| input.raw.viewports.contains_key(&id)) {
                root_saw.push((focused(ROOT), focused(id)));
            }
            ctx.show_viewport_immediate(id, builder.clone(), |ui, _| {
                asked_to_close.push(ui.input(|input| input.viewport().close_requested()));
            });
        });
        windows.frame(&mut app);
        windows.focus(Some(id));
        windows.frame(&mut app);
        windows.close(id);
        windows.frame(&mut app);
        windows.focus(None);
        windows.frame(&mut app);
        let (yes, no) = (Some(true), Some(false));
        assert_eq!(root_saw, [(no, no), (no, yes), (no, yes)]);
        assert_eq!(asked_to_close, [false, false, true, false]);
    }

    #[test]
    fn a_minimised_root_runs_its_logic_alone_unless_a_child_is_up() {
        #[derive(Default)]
        struct Counted {
            logic: usize,
            ui: usize,
            keys: usize,
            child: bool,
        }
        impl eframe::App for Counted {
            fn logic(&mut self, _: &Context, _: &mut eframe::Frame) {
                self.logic += 1;
            }
            fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
                self.ui += 1;
                self.keys += ui.input(|input| input.events.len());
                if self.child {
                    let (id, builder) = child("dialog");
                    (ui.ctx()).show_viewport_immediate(id, builder, |_, _| {});
                }
            }
        }
        let windows = Windows::new(SIZE);
        let mut app = Counted::default();
        windows.frame(&mut app);
        windows.minimise(ROOT, true);
        windows.give(ROOT, [key(Key::Space)]);
        windows.frame(&mut app);
        assert_eq!((app.logic, app.ui, app.keys), (2, 1, 0));
        windows.minimise(ROOT, false);
        app.child = true;
        windows.frame(&mut app);
        assert_eq!((app.logic, app.ui, app.keys), (3, 2, 1), "the key waited");
        windows.minimise(ROOT, true);
        windows.frame(&mut app);
        assert_eq!((app.logic, app.ui), (4, 3));
    }

    #[test]
    fn the_shell_runs_whole_frames_here_and_keeps_its_panes_in_the_one_window() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut rt = crate::calibration_tests::runtime(dir.path(), false);
        let palette = crossfx_ui::Palette::new(crossfx_core::ThemeMode::Dark);
        let mut shell = crate::Shell::new(&mut rt, palette);
        let windows = Windows::new(SIZE);
        shell.open_settings();
        shell.confirm = Some(crate::Confirm::ResetPresets);
        for _ in 0..3 {
            windows.frame(&mut shell);
        }
        assert!(windows.children().is_empty());
        let size = shell.surface_size(1.0);
        assert_eq!(windows.window(ROOT).expect("the root").pixels, size.round());
        // A key goes the whole way: the question on top has it.
        windows.give(ROOT, [key(Key::Escape)]);
        windows.frame(&mut shell);
        assert!(shell.confirm.is_none() && shell.settings.is_some());
    }
}
