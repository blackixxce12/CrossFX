//! The page of the headphone profiles' list (design R-3): find the headphones by name, choose one of
//! their profiles.
//!
//! The list is OPRA's, whose terms ask a browser of it for three things, all in [`about`] and on
//! every stage of the page: the project's logo, a line on what the project is, and a link to it. A
//! profile names its author first and larger than the project, here and on the profile's page.
//!
//! What is drawn comes from the list, so from a server: the application has cleaned it of control
//! characters and cut it short (`crossfx_core::opra`), every line is elided at its row's edge, and
//! the one link goes to an address of CrossFX's own.

use super::{BACK, OPEN_CATALOGUE, OcAction, Page, layout};
use crate::dialogs::{draw_truncated, link_in, normal_font, small_font};
use crate::theme::{FxColor, Palette};
use crossfx_core::i18n::tr;
use egui::{
    Align2, Color32, ColorImage, CornerRadius, Id, Rect, Role, Sense, Stroke, StrokeKind,
    TextureHandle, TextureOptions, Ui, Vec2, WidgetInfo, pos2, vec2,
};

/// The project's name, as its logo reads: for a screen reader, and for the profile page's link.
pub const OPRA: &str = "OPRA";
/// The project's page, as the link shows it.
const OPRA_PAGE: &str = "github.com/opra-project/OPRA";
pub const ABOUT_OPRA: &str = "Headphone data: OPRA, an open community project (CC BY-SA 4.0).";
pub const DOWNLOAD_LIST: &str = "Download the list (about 2 MB)";
pub const ONLY_WHEN_PRESSED: &str = "CrossFX asks opra.roonlabs.net for the list only when you \
                                     press this. The request does not say which headphones you \
                                     have.";
pub const DOWNLOADING_LIST: &str = "Downloading the list…";
pub const READING_LIST: &str = "Reading the list…";
/// The empty search field's words.
pub const BRAND_AND_MODEL: &str = "Brand and model";
pub const NO_MATCH: &str = "No match. Try fewer words, or use a file from autoeq.app.";
/// `%s` is a number, 50.
pub const FIRST_ONLY: &str = "Only the first %s are shown. Type more of the name.";
/// `%s` is a profile's author.
pub const BY: &str = "By %s";
/// `%s` is who measured the headphones a profile is for.
pub const MEASURED_BY: &str = "Measured by %s";
/// `%s` is a date, `2026-12-24`.
pub const LIST_OF: &str = "List of %s";
pub const UPDATE_LIST: &str = "Update the list";
pub const DELETE_LIST: &str = "Delete the list";
pub const NOT_DOWNLOADED: &str = "CrossFX could not download the list.";
pub const NOT_DOWNLOADED_SAVED_WORKS: &str =
    "CrossFX could not download the list. The saved one still works.";
pub const INSTALL_CURL: &str = "Install curl to download the list.";
pub const LIST_DAMAGED: &str = "The downloaded list is damaged and was not used.";
pub const SAVED_UNREADABLE: &str = "The saved list cannot be read. Download it again.";
pub const LIST_NOT_SAVED: &str =
    "The list could not be saved. It is here only until this window closes.";
pub const LIST_NOT_DELETED: &str = "CrossFX could not delete the list.";

/// The project's logo, as the project publishes it (`images/opra_logo.png`): black on nothing.
const LOGO: &[u8] = include_bytes!("../../../../../assets/opra/opra_logo.png");
/// Its height in the window, in points; its width follows from its own proportions.
const LOGO_HEIGHT: f32 = 22.0;
/// The room kept clear beside it.
const LOGO_MARGIN: f32 = 14.0;

const LINE: f32 = 18.0;
const FIELD_HEIGHT: f32 = 28.0;
const MODEL_ROW: f32 = 28.0;
const PROFILE_ROW: f32 = 42.0;
/// The most characters the search field takes.
const MOST_TYPED: usize = 60;

/// What is typed into the search field, small enough to travel in an action.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Query {
    bytes: [u8; Self::ROOM],
    len: u8,
}

impl Query {
    const ROOM: usize = 160;

    /// `text`, or as much of its beginning as there is room for.
    #[must_use]
    pub fn new(text: &str) -> Self {
        let text = &text[..text.floor_char_boundary(Self::ROOM)];
        let mut bytes = [0; Self::ROOM];
        bytes[..text.len()].copy_from_slice(text.as_bytes());
        Self {
            bytes,
            len: text.len() as u8,
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or_default()
    }
}

impl std::fmt::Debug for Query {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Query").field(&self.as_str()).finish()
    }
}

/// One profile of the chosen model.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProfileRow {
    /// "By …", translated.
    pub by: String,
    /// What else is said of it; may be empty.
    pub details: String,
}

/// The chosen model.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ModelView {
    pub name: String,
    pub profiles: Vec<ProfileRow>,
}

/// What the page shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CatalogueView {
    /// There is a list: it can be searched. Without one the page offers to download it.
    pub list: bool,
    /// What is being done, translated: nothing else can be asked for meanwhile.
    pub busy: Option<String>,
    /// "List of …", translated, when its date is known.
    pub dated: Option<String>,
    pub query: String,
    /// The models found, by name.
    pub found: Vec<String>,
    /// What is said under them, translated: that there are none, or more.
    pub note: Option<String>,
    /// The model chosen, whose profiles are shown in place of the search.
    pub model: Option<ModelView>,
}

/// What the user did on the page, and what of its own the rest of the window offers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CatalogueAction {
    /// The way here from the profile page.
    Open,
    /// From a model's profiles to the search, from the search to the profile page.
    Back,
    /// "Download the list", "Update the list".
    Download,
    Delete,
    Search(Query),
    /// The model in this place of [`CatalogueView::found`].
    Choose(usize),
    /// The profile in this place of [`ModelView::profiles`].
    Pick(usize),
    /// The project's page, in the user's browser.
    OpenProject,
}

/// Draw it. The device's name is above it, the message (`OutputCalibrationView::message`) below.
pub(super) fn draw(page: &mut Page<'_, '_>, view: &CatalogueView) {
    if let Some(model) = &view.model {
        page.heading(&model.name);
        about(page);
        profiles(page, model);
        footer(page, &[]);
        return;
    }
    page.heading(&tr(OPEN_CATALOGUE));
    about(page);
    if view.list {
        search(page, view);
        let idle = view.busy.is_none();
        footer(
            page,
            &[
                (tr(DELETE_LIST), CatalogueAction::Delete, idle),
                (tr(UPDATE_LIST), CatalogueAction::Download, idle),
            ],
        );
        return;
    }
    page.words(&tr(ONLY_WHEN_PRESSED), 3.0);
    let download = tr(DOWNLOAD_LIST);
    page.button_row(&[(
        download.as_str(),
        OcAction::Catalogue(CatalogueAction::Download),
        view.busy.is_none(),
    )]);
    if let Some(busy) = &view.busy {
        page.small_line(busy, FxColor::HighlightedText, LINE);
    }
    footer(page, &[]);
}

/// What OPRA asks for: its logo, what it is, and the way to it (module docs).
fn about(page: &mut Page<'_, '_>) {
    let row = page.row(2.0 * LINE);
    let ppp = page.ui.ctx().pixels_per_point();
    let mut left = row.left();
    if let Some(texture) = logo_texture(page.ui) {
        // Its own pixels, each on one of the screen's: sharp at every scale.
        let size = texture.resolution_vec2() / ppp;
        let place = Align2::LEFT_CENTER.align_size_within_rect(size, row);
        let min = pos2(
            (place.left() * ppp).round() / ppp,
            (place.top() * ppp).round() / ppp,
        );
        let place = Rect::from_min_size(min, size);
        page.ui.painter().image(
            texture.id(),
            place,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            page.palette.color(FxColor::DefaultText),
        );
        let response = page
            .ui
            .interact(place, page.id.with("opra_logo"), Sense::hover());
        response.widget_info(|| WidgetInfo::labeled(Role::Image, true, OPRA));
        left = place.right() + LOGO_MARGIN;
    }
    let text = Rect::from_min_max(pos2(left, row.top()), row.max);
    super::draw_wrapped(
        page.ui.painter(),
        &tr(ABOUT_OPRA),
        small_font(),
        page.palette.color(FxColor::DefaultText),
        text,
    );
    let row = page.row(LINE);
    project_link(page, row, OPRA_PAGE, Align2::LEFT_CENTER);
}

/// The link to the project, reading `text`.
pub(super) fn project_link(page: &mut Page<'_, '_>, rect: Rect, text: &str, align: Align2) {
    let id = page.id.with("opra_link");
    let response = link_in(page.ui, rect, text, small_font(), page.palette, align, id);
    response.widget_info(|| WidgetInfo::labeled(Role::Link, true, text));
    if response.has_focus() {
        focus_ring(page.ui, response.rect.expand(2.0), page.palette);
    }
    page.response.push_if(
        response.clicked(),
        OcAction::Catalogue(CatalogueAction::OpenProject),
    );
}

/// The logo's shape in the screen's pixels: white, to be drawn in the theme's colour.
fn logo_texture(ui: &Ui) -> Option<TextureHandle> {
    let ctx = ui.ctx();
    let height = (LOGO_HEIGHT * ctx.pixels_per_point()).round().max(1.0) as usize;
    let id = Id::unique("fx_opra_logo");
    if let Some(kept) = ctx.data(|data| data.get_temp::<TextureHandle>(id))
        && kept.resolution()[1] == height
    {
        return Some(kept);
    }
    let texture = ctx.load_texture("opra_logo", shape(LOGO, height)?, TextureOptions::LINEAR);
    ctx.data_mut(|data| data.insert_temp(id, texture.clone()));
    Some(texture)
}

/// The shape of the PNG `picture`, by its alpha alone, `height` pixels high and in its own
/// proportions. Each pixel is the average of all that fall on it, so that the thin loops of the
/// logo stay even at a thirtieth of its size.
fn shape(picture: &[u8], height: usize) -> Option<ColorImage> {
    let picture = tiny_skia::Pixmap::decode_png(picture).ok()?;
    let (from_w, from_h) = (picture.width() as usize, picture.height() as usize);
    let width = ((from_w * height) as f32 / from_h as f32).round().max(1.0) as usize;
    let alpha = picture.pixels();
    // The part of each source pixel in `[from, to)`, along one side.
    let weights = |at: usize, to: usize, from: usize| {
        let scale = from as f32 / to as f32;
        let (low, high) = (at as f32 * scale, (at + 1) as f32 * scale);
        let first = low as usize;
        let last = (high.ceil() as usize).min(from);
        (first..last).map(move |index| {
            let covered = high.min((index + 1) as f32) - low.max(index as f32);
            (index, covered.max(0.0) / scale)
        })
    };
    let mut pixels = Vec::with_capacity(width * height);
    for y in 0..height {
        for x in 0..width {
            let mut sum = 0.0_f32;
            for (row, down) in weights(y, height, from_h) {
                for (column, across) in weights(x, width, from_w) {
                    let covered = f32::from(alpha[row * from_w + column].alpha());
                    sum += covered * down * across;
                }
            }
            pixels.push(Color32::from_white_alpha(
                sum.round().clamp(0.0, 255.0) as u8
            ));
        }
    }
    Some(ColorImage::new([width, height], pixels))
}

/// The search field, what it found, and the list's date.
fn search(page: &mut Page<'_, '_>, view: &CatalogueView) {
    let row = page.row(FIELD_HEIGHT);
    let changed = field(page, row, &view.query);
    let top = page.y;
    let bottom = page.buttons_top() - layout::MESSAGE_HEIGHT - LINE - 2.0 * layout::GAP;
    let place = page.row((bottom - top).max(0.0));
    let (id, palette) = (page.id, page.palette);
    let mut chosen = None;
    scrolled(page.ui, place, "found", changed, |ui| {
        for (index, name) in view.found.iter().enumerate() {
            let row = list_row(ui, palette, id.with(("model", index)), MODEL_ROW, name);
            if row.clicked() {
                chosen = Some(index);
            }
            let inner = row.rect.shrink2(vec2(8.0, 0.0));
            line(ui, palette, inner, name, FxColor::HighlightedText);
        }
        if let Some(note) = &view.note {
            ui.add(egui::Label::new(
                egui::RichText::new(note)
                    .font(small_font())
                    .color(palette.color(FxColor::DefaultText)),
            ));
        }
    });
    if let Some(index) = chosen {
        let action = CatalogueAction::Choose(index);
        page.response.push(OcAction::Catalogue(action));
    }
    let state = view.busy.as_ref().or(view.dated.as_ref());
    page.small_line(state.map_or("", String::as_str), FxColor::DefaultText, LINE);
}

/// The search field in `rect`; whether its text changed. It has the keyboard when it appears.
fn field(page: &mut Page<'_, '_>, rect: Rect, query: &str) -> bool {
    let palette = page.palette;
    let id = page.id.with("search");
    let painter = page.ui.painter();
    painter.rect_filled(
        rect,
        CornerRadius::same(4),
        palette.color(FxColor::DefaultFill),
    );
    let mut text = query.to_owned();
    let inner = rect.shrink(2.0);
    let response = page.ui.place(
        inner,
        egui::TextEdit::singleline(&mut text)
            .id(id)
            .font(normal_font())
            .text_color(palette.color(FxColor::HighlightedText))
            .hint_text(
                egui::RichText::new(tr(BRAND_AND_MODEL))
                    .font(normal_font())
                    .color(palette.color(FxColor::HintText)),
            )
            .char_limit(MOST_TYPED)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::symmetric(8, 2))
            .align(Align2::LEFT_CENTER)
            .min_size(inner.size())
            .desired_width(inner.width() - 16.0),
    );
    // Drawn for the first time, or again after another page or stage: ready to type. Not at every
    // frame without the focus, which Escape could then never take from it.
    let frame = page.ui.ctx().cumulative_frame_nr();
    let shown = id.with("shown");
    let before = page.ui.data(|data| data.get_temp::<u64>(shown));
    if before.is_none_or(|before| before + 1 < frame) {
        response.request_focus();
    }
    page.ui.data_mut(|data| data.insert_temp(shown, frame));
    if response.has_focus() {
        focus_ring(page.ui, rect, palette);
    }
    let changed = text != query;
    if changed {
        let action = CatalogueAction::Search(Query::new(&text));
        page.response.push(OcAction::Catalogue(action));
    }
    changed
}

/// The profiles of the chosen model: who made each, then what is said of it.
fn profiles(page: &mut Page<'_, '_>, model: &ModelView) {
    let bottom = page.buttons_top() - layout::MESSAGE_HEIGHT - layout::GAP;
    let place = page.row((bottom - page.y).max(0.0));
    let (id, palette) = (page.id, page.palette);
    let mut picked = None;
    scrolled(page.ui, place, "profiles", false, |ui| {
        for (index, profile) in model.profiles.iter().enumerate() {
            let name = if profile.details.is_empty() {
                profile.by.clone()
            } else {
                format!("{}, {}", profile.by, profile.details)
            };
            let row = list_row(ui, palette, id.with(("profile", index)), PROFILE_ROW, &name);
            if row.clicked() {
                picked = Some(index);
            }
            let inner = row.rect.shrink2(vec2(8.0, 3.0));
            let (by, details) = if profile.details.is_empty() {
                (inner, None)
            } else {
                let (by, details) = inner.split_top_bottom_at_y(inner.top() + 20.0);
                (by, Some(details))
            };
            line(ui, palette, by, &profile.by, FxColor::HighlightedText);
            if let Some(rect) = details {
                draw_truncated(
                    ui.painter(),
                    &profile.details,
                    small_font(),
                    palette.color(FxColor::DefaultText),
                    rect,
                    Align2::LEFT_CENTER,
                );
            }
        }
    });
    if let Some(index) = picked {
        let action = CatalogueAction::Pick(index);
        page.response.push(OcAction::Catalogue(action));
    }
}

/// `add` in a list that scrolls within `place`; `top`: from its beginning again.
fn scrolled(ui: &mut Ui, place: Rect, salt: &str, top: bool, add: impl FnOnce(&mut Ui)) {
    let builder = egui::UiBuilder::new().max_rect(place).id_salt(salt);
    ui.scope_builder(builder, |ui| {
        ui.set_clip_rect(place.intersect(ui.clip_rect()));
        let mut area = egui::ScrollArea::vertical()
            .id_salt(salt)
            .auto_shrink([false, false])
            .max_height(place.height());
        if top {
            area = area.vertical_scroll_offset(0.0);
        }
        area.show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            add(ui);
        });
    });
}

/// A row of a list, as wide as the list: pressed by the pointer or, in focus, by the keyboard.
fn list_row(ui: &mut Ui, palette: Palette, id: Id, height: f32, name: &str) -> egui::Response {
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(4),
            palette.color(FxColor::DefaultFill),
        );
    }
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if response.has_focus() {
        focus_ring(ui, rect.shrink(1.0), palette);
        if response.gained_focus() {
            ui.scroll_to_rect(rect, None);
        }
    }
    response
}

fn focus_ring(ui: &Ui, rect: Rect, palette: Palette) {
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(
            1.0,
            palette.color(FxColor::HighlightedText).gamma_multiply(0.5),
        ),
        StrokeKind::Inside,
    );
}

fn line(ui: &Ui, palette: Palette, rect: Rect, text: &str, colour: FxColor) {
    draw_truncated(
        ui.painter(),
        text,
        normal_font(),
        palette.color(colour),
        rect,
        Align2::LEFT_CENTER,
    );
}

/// "Back" at the left and `right` at the right edge, all of them narrower together where a
/// language's words need more than the row has.
fn footer(page: &mut Page<'_, '_>, right: &[(String, CatalogueAction, bool)]) {
    let top = page.buttons_top();
    let (from, to) = (
        page.content.left() + layout::MARGIN,
        page.content.right() - layout::MARGIN,
    );
    let back = tr(BACK);
    let back_width = page.label_width(&back);
    let widths: Vec<f32> = (right.iter())
        .map(|(label, ..)| page.label_width(label))
        .collect();
    let gaps = right.len() as f32 * layout::GAP;
    let wanted: f32 = back_width + widths.iter().sum::<f32>();
    let scale = ((to - from - gaps).max(0.0) / wanted).min(1.0);
    let place = |x: f32, width: f32| {
        Rect::from_min_size(pos2(x, top), vec2(width * scale, layout::BUTTON_HEIGHT))
    };
    page.button(
        place(from, back_width),
        &back,
        OcAction::Catalogue(CatalogueAction::Back),
        true,
    );
    let mut x = to;
    for ((label, action, enabled), width) in right.iter().zip(widths).rev() {
        x -= width * scale;
        page.button(
            place(x, width),
            label,
            OcAction::Catalogue(*action),
            *enabled,
        );
        x -= layout::GAP;
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::sample;
    use super::super::{OcPage, OutputCalibrationDialog, OutputCalibrationView, ProfileView};
    use super::*;
    use crate::assets::AssetCache;
    use crossfx_core::ThemeMode;
    use egui::{Event, Modifiers, PointerButton, Pos2};

    /// What one frame painted: each text, where it stands and what of that is seen.
    type Texts = Vec<(String, Rect, Rect)>;

    /// The window over `view`, frame after frame.
    struct Window {
        ctx: egui::Context,
        assets: AssetCache,
        size: Vec2,
    }

    impl Window {
        fn new(size: Vec2) -> Self {
            Self {
                ctx: crate::dialogs::tests::test_context(),
                assets: AssetCache::new(),
                size,
            }
        }

        fn frame(
            &mut self,
            view: &OutputCalibrationView,
            events: Vec<Event>,
        ) -> (Vec<OcAction>, Texts) {
            let outer = Rect::from_min_size(Pos2::ZERO, self.size);
            let input = egui::RawInput {
                screen_rect: Some(outer),
                events,
                ..Default::default()
            };
            let mut actions = Vec::new();
            let mut output = self.ctx.run_ui(input, |ui| {
                actions = OutputCalibrationDialog::new(view)
                    .show(
                        ui,
                        outer,
                        Palette::new(ThemeMode::Dark),
                        &mut self.assets,
                        "test",
                    )
                    .actions;
            });
            let texts = std::mem::take(&mut output.shapes)
                .into_iter()
                .filter_map(|clipped| match clipped.shape {
                    egui::Shape::Text(text) => {
                        let rect = text.galley.rect.translate(text.pos.to_vec2());
                        let seen = rect.intersect(clipped.clip_rect);
                        Some((text.galley.text().to_owned(), rect, seen))
                    }
                    _ => None,
                })
                .collect();
            output.drop_without_applying_deltas();
            (actions, texts)
        }

        /// Press what reads `label`: everything the click brought.
        fn click(&mut self, view: &OutputCalibrationView, label: &str) -> Vec<OcAction> {
            self.frame(view, Vec::new());
            let (_, texts) = self.frame(view, Vec::new());
            let pos = texts
                .iter()
                .find(|(text, ..)| text == label)
                .unwrap_or_else(|| panic!("{label} in {texts:?}"))
                .1
                .center();
            let press = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            let mut actions = Vec::new();
            for events in [
                vec![Event::PointerMoved(pos)],
                vec![press(true)],
                vec![press(false)],
                Vec::new(),
            ] {
                actions.extend(self.frame(view, events).0);
            }
            actions
        }
    }

    fn page(view: CatalogueView) -> OutputCalibrationView {
        OutputCalibrationView {
            catalogue_page: Some(view),
            message: None,
            ..sample(OcPage::Catalogue)
        }
    }

    fn found() -> CatalogueView {
        CatalogueView {
            list: true,
            dated: Some("List of 2026-12-24".to_owned()),
            query: "acme".to_owned(),
            found: vec!["Acme One".to_owned(), "Acme Two".to_owned()],
            ..CatalogueView::default()
        }
    }

    fn chosen() -> CatalogueView {
        CatalogueView {
            model: Some(ModelView {
                name: "Acme One".to_owned(),
                profiles: vec![
                    ProfileRow {
                        by: "By Somebody".to_owned(),
                        details: "Made-up target".to_owned(),
                    },
                    ProfileRow {
                        by: "By Another".to_owned(),
                        details: String::new(),
                    },
                ],
            }),
            ..found()
        }
    }

    fn act(action: CatalogueAction) -> OcAction {
        OcAction::Catalogue(action)
    }

    #[test]
    fn every_button_row_and_link_asks_for_its_own_thing() {
        use CatalogueAction as A;
        let empty = page(CatalogueView::default());
        let (found, chosen) = (page(found()), page(chosen()));
        for (view, label, action) in [
            (&empty, DOWNLOAD_LIST, A::Download),
            (&empty, OPRA_PAGE, A::OpenProject),
            (&empty, BACK, A::Back),
            (&found, "Acme One", A::Choose(0)),
            (&found, "Acme Two", A::Choose(1)),
            (&found, UPDATE_LIST, A::Download),
            (&found, DELETE_LIST, A::Delete),
            (&found, OPRA_PAGE, A::OpenProject),
            (&found, BACK, A::Back),
            (&chosen, "By Somebody", A::Pick(0)),
            (&chosen, "By Another", A::Pick(1)),
            (&chosen, OPRA_PAGE, A::OpenProject),
            (&chosen, BACK, A::Back),
        ] {
            let mut window = Window::new(view.window_size());
            assert_eq!(window.click(view, label), [act(action)], "{label}");
        }
    }

    #[test]
    fn nothing_can_be_asked_for_twice_while_the_list_is_on_its_way() {
        let busy = Some(DOWNLOADING_LIST.to_owned());
        let empty = page(CatalogueView {
            busy: busy.clone(),
            ..CatalogueView::default()
        });
        let found = page(CatalogueView { busy, ..found() });
        for (view, label) in [
            (&empty, DOWNLOAD_LIST),
            (&found, UPDATE_LIST),
            (&found, DELETE_LIST),
        ] {
            let mut window = Window::new(view.window_size());
            assert!(window.click(view, label).is_empty(), "{label}");
            let (_, texts) = window.frame(view, Vec::new());
            assert!(texts.iter().any(|(text, ..)| text == DOWNLOADING_LIST));
        }
        // What is there can still be searched and chosen from.
        let mut window = Window::new(found.window_size());
        let chosen = window.click(&found, "Acme Two");
        assert_eq!(chosen, [act(CatalogueAction::Choose(1))]);
    }

    #[test]
    fn the_search_field_is_ready_to_type_in_and_escape_lets_go_of_it_first() {
        let mut view = page(CatalogueView {
            query: String::new(),
            found: Vec::new(),
            ..found()
        });
        let mut window = Window::new(view.window_size());
        window.frame(&view, Vec::new());
        window.frame(&view, Vec::new());
        let (actions, _) = window.frame(&view, vec![Event::Text("hd".to_owned())]);
        assert_eq!(actions, [act(CatalogueAction::Search(Query::new("hd")))]);
        if let Some(page) = view.catalogue_page.as_mut() {
            page.query = "hd".to_owned();
        }
        let (actions, texts) = window.frame(&view, vec![Event::Paste("650\n".to_owned())]);
        assert!(texts.iter().any(|(text, ..)| text.starts_with("hd650")));
        let [OcAction::Catalogue(CatalogueAction::Search(query))] = actions[..] else {
            panic!("{actions:?}");
        };
        assert_eq!(query.as_str().trim_end(), "hd650");
        let escape = || Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        assert!(window.frame(&view, vec![escape()]).0.is_empty());
        window.frame(&view, Vec::new());
        assert!(!window.ctx.text_edit_focused());
        assert_eq!(window.frame(&view, vec![escape()]).0, [OcAction::Escape]);
        // Another stage and back: ready again.
        window.frame(&page(chosen()), Vec::new());
        window.frame(&page(chosen()), Vec::new());
        window.frame(&view, Vec::new());
        window.frame(&view, Vec::new());
        assert!(window.ctx.text_edit_focused());
    }

    /// Whatever the list holds, and in a window narrower than any: what is seen stays inside the
    /// window, and nothing is drawn over the buttons.
    #[test]
    fn long_and_odd_names_stay_in_their_rows_in_a_wide_and_in_a_narrow_window() {
        let odd = [
            "W".repeat(100),
            "\u{645}\u{631}\u{62D}\u{628}\u{627} ".repeat(16),
            "a\u{301}\u{302}\u{303}\u{304}\u{305}".repeat(16),
            "漢字".repeat(50),
            "🎧".repeat(100),
            String::new(),
        ];
        let long = "lange Wörter ohne Ende ".repeat(8);
        let many: Vec<String> = odd.iter().cycle().take(50).cloned().collect();
        let views = [
            CatalogueView {
                busy: Some(long.clone()),
                ..CatalogueView::default()
            },
            CatalogueView {
                list: true,
                dated: Some(long.clone()),
                query: "W".repeat(60),
                found: many.clone(),
                note: Some(long.clone()),
                ..CatalogueView::default()
            },
            CatalogueView {
                list: true,
                note: Some(long.clone()),
                ..CatalogueView::default()
            },
            CatalogueView {
                list: true,
                model: Some(ModelView {
                    name: "W".repeat(200),
                    profiles: (many.iter())
                        .map(|name| ProfileRow {
                            by: name.clone(),
                            details: name.clone(),
                        })
                        .collect(),
                }),
                ..CatalogueView::default()
            },
        ];
        for size in [
            super::layout::WINDOW_SIZE,
            vec2(300.0, 567.0),
            vec2(120.0, 567.0),
        ] {
            for view in &views {
                let view = page(view.clone());
                let mut window = Window::new(size);
                window.frame(&view, Vec::new());
                let (_, texts) = window.frame(&view, Vec::new());
                let back = texts
                    .iter()
                    .find(|(text, ..)| text == BACK)
                    .expect("the way back")
                    .1;
                let screen = Rect::from_min_size(Pos2::ZERO, size).expand(0.5);
                for (text, _, seen) in texts.iter().filter(|(.., seen)| seen.is_positive()) {
                    assert!(
                        screen.contains_rect(*seen),
                        "{size:?}: {text:?} at {seen:?}"
                    );
                    assert!(
                        text == BACK || !seen.shrink(1.0).intersects(back),
                        "{size:?}: {text:?} is over Back"
                    );
                }
            }
        }
    }

    #[test]
    fn a_footer_longer_than_its_row_is_made_narrower_and_overlaps_nothing() {
        let ctx = crate::dialogs::tests::test_context();
        crate::dialogs::tests::frame(&ctx, |ui| {
            let content = Rect::from_min_size(Pos2::ZERO, layout::CONTENT_SIZE);
            let mut response = crate::dialogs::DialogResponse::default();
            let mut page = Page {
                ui,
                content,
                palette: Palette::new(ThemeMode::Dark),
                id: Id::unique("footer"),
                response: &mut response,
                y: 0.0,
                next_button: 0,
            };
            let long = "Die Liste der Kopfhörer aktualisieren".to_owned();
            footer(
                &mut page,
                &[
                    (long.clone(), CatalogueAction::Delete, true),
                    (long, CatalogueAction::Download, true),
                ],
            );
        });
        let names = [
            (0_u32, BACK),
            (1, "Die Liste der Kopfhörer aktualisieren"),
            (2, "Die Liste der Kopfhörer aktualisieren"),
        ];
        let rects: Vec<Rect> = names
            .iter()
            .filter_map(|(salt, name)| {
                let salt = Id::unique("footer").with(("button", *salt, *name));
                let id = Id::unique("fx_text_button").with(salt);
                ctx.read_response(id).map(|response| response.rect)
            })
            .collect();
        assert_eq!(rects.len(), 3);
        for (index, rect) in rects.iter().enumerate() {
            assert!(rect.left() >= layout::MARGIN - 0.5);
            assert!(rect.right() <= layout::CONTENT_SIZE.x - layout::MARGIN + 0.5);
            for other in &rects[index + 1..] {
                assert!(!rect.shrink(0.5).intersects(*other), "{rects:?}");
            }
        }
    }

    #[test]
    fn a_profile_from_the_list_names_its_author_over_the_project_and_links_to_it() {
        let view = sample(OcPage::Profile);
        let mut window = Window::new(view.window_size());
        window.frame(&view, Vec::new());
        let (_, texts) = window.frame(&view, Vec::new());
        let height = |label: &str| {
            texts
                .iter()
                .find(|(text, ..)| text == label)
                .unwrap_or_else(|| panic!("{label} in {texts:?}"))
                .1
                .height()
        };
        assert!(height("By Somebody") > height(OPRA));
        let project = act(CatalogueAction::OpenProject);
        assert_eq!(window.click(&view, OPRA), [project]);
        let open = act(CatalogueAction::Open);
        assert_eq!(window.click(&view, OPEN_CATALOGUE), [open]);
        // One from a file names neither, and the page without a profile leads here too.
        let mut file = view.clone();
        if let Some(profile) = file.profile_page.as_mut() {
            (profile.by, profile.from_opra) = (None, false);
        }
        let (_, texts) = Window::new(view.window_size()).frame(&file, Vec::new());
        assert!(texts.iter().all(|(text, ..)| text != OPRA));
        file.profile_page = Some(ProfileView::default());
        assert_eq!(
            Window::new(view.window_size()).click(&file, OPEN_CATALOGUE),
            [open]
        );
    }

    #[test]
    fn the_logo_is_a_shape_on_nothing_and_keeps_its_proportions_at_every_scale() {
        let whole = tiny_skia::Pixmap::decode_png(LOGO).expect("a PNG");
        assert_eq!((whole.width(), whole.height()), (1590, 628));
        let alphas = || whole.pixels().iter().map(|pixel| f64::from(pixel.alpha()));
        assert!(alphas().any(|alpha| alpha == 0.0), "it has a background");
        assert!(alphas().any(|alpha| alpha == 255.0));
        let covered = alphas().sum::<f64>() / f64::from(1590 * 628) / 255.0;
        for scale in [1.0_f32, 1.25, 1.5, 1.75, 2.0] {
            let height = (LOGO_HEIGHT * scale).round() as usize;
            let small = shape(LOGO, height).expect("drawn");
            let [width, high] = small.resolution();
            assert_eq!(high, height);
            let proportions = width as f32 / height as f32;
            assert!((proportions - 1590.0 / 628.0).abs() < 0.5 / height as f32 + 1e-3);
            let ink: f64 = small
                .pixels()
                .iter()
                .map(|pixel| f64::from(pixel.a()))
                .sum();
            let ink = ink / (width * height) as f64 / 255.0;
            assert!((ink - covered).abs() < 0.01, "{ink} for {covered}");
        }
        assert!(shape(b"not a picture", 22).is_none());
    }

    /// Every sentence of the page in the lines it is given, in every language.
    #[test]
    fn every_language_fits_the_words_of_the_page() {
        let ctx = crate::dialogs::tests::test_context();
        let across = layout::CONTENT_SIZE.x - 2.0 * layout::MARGIN;
        let beside_logo = across - LOGO_HEIGHT * 1590.0 / 628.0 - LOGO_MARGIN - 1.0;
        let mut problems = Vec::new();
        crate::dialogs::tests::frame(&ctx, |ui| {
            for (key, width, lines) in [
                (ABOUT_OPRA, beside_logo, 2),
                (ONLY_WHEN_PRESSED, across, 3),
                (DOWNLOADING_LIST, across, 1),
                (READING_LIST, across, 1),
                (LIST_OF, across, 1),
                (NO_MATCH, across - 16.0, 2),
                (FIRST_ONLY, across - 16.0, 2),
                (NOT_DOWNLOADED, across, 2),
                (NOT_DOWNLOADED_SAVED_WORKS, across, 2),
                (INSTALL_CURL, across, 2),
                (LIST_DAMAGED, across, 2),
                (SAVED_UNREADABLE, across, 2),
                (LIST_NOT_SAVED, across, 2),
                (LIST_NOT_DELETED, across, 2),
            ] {
                for (code, text) in crate::dialogs::tests::every_translation(key) {
                    let text = text.replace("%s", "2026-12-24");
                    let font = small_font();
                    let drawn = ui.painter().layout(text, font, Color32::PLACEHOLDER, width);
                    if drawn.rows.len() > lines {
                        problems.push(format!("{code}: {key:?} takes {} lines", drawn.rows.len()));
                    }
                }
            }
        });
        assert!(problems.is_empty(), "{problems:#?}");
    }

    #[test]
    fn a_query_is_cut_between_two_characters_and_reads_back() {
        for text in ["", "HD 650", "наушники"] {
            assert_eq!(Query::new(text).as_str(), text);
        }
        let long = "é漢".repeat(100);
        let query = Query::new(&long);
        assert!(long.starts_with(query.as_str()));
        assert!(query.as_str().len() > Query::ROOM - 4);
        assert_eq!(format!("{:?}", Query::new("a")), "Query(\"a\")");
    }
}
