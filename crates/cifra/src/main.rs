//! Cifra workbook surface: ribbon, formula bar, grid, and sheet tabs.
//! Cell text is stored and shown as typed. Nothing here evaluates a formula.

mod i18n;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::{ScrollableElement, Scrollbar, ScrollbarHandle, ScrollbarMode};
use gpui_kit::component::Sizable;
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, Entity, FocusHandle, Focusable, FontWeight, KeyDownEvent, Pixels,
    Point, ScrollDelta, ScrollEvent, Size, Subscription, TitlebarOptions, Window, WindowBounds,
    WindowOptions, application, assets, div, init, open_window, point, px, rgb, size,
};
use i18n::{text, Message};
use shell::theme::{
    ACTIVE, CANVAS, CUT, DISABLED, GREEN, GREEN_DARK, GRID, HOVER, INK, LINE, MUTED, SCROLL_THUMB,
    SCROLL_THUMB_ACTIVE, SCROLL_TRACK, SELECTED, WHITE,
};
use shell::{initial_locale, Locale};

/// One worksheet, same limits as Excel: column XFD and row 1048576.
/// Only the rows and columns inside the viewport are built.
const SHEET_COLUMNS: usize = 16_384;
const SHEET_ROWS: usize = 1_048_576;
const CELL_WIDTH: f32 = 96.;
const CELL_HEIGHT: f32 = 22.;
const HEADING_WIDTH: f32 = 46.;
const OVERSCAN: usize = 2;
/// Extra viewports kept past the current page. The thumb shrinks as this runway grows.
const SCROLL_RUNWAY: f64 = 3.;
/// Viewports the scrollbar represents at the origin, so the thumb starts at about a quarter.
const SCROLL_MIN_PAGES: f64 = 4.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Align {
    Left,
    Center,
    Right,
}

impl Default for Align {
    fn default() -> Self {
        Self::Left
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Cell {
    text: String,
    bold: bool,
    italic: bool,
    underline: bool,
    align: Align,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            text: String::new(),
            bold: false,
            italic: false,
            underline: false,
            align: Align::Left,
        }
    }
}

impl Cell {
    fn is_blank(&self) -> bool {
        self.text.is_empty()
            && !self.bold
            && !self.italic
            && !self.underline
            && self.align == Align::Left
    }
}

struct Sheet {
    number: usize,
    cells: HashMap<(usize, usize), Cell>,
    selected_col: usize,
    selected_row: usize,
    /// Scroll of this sheet, in pixels. The window keeps one viewport and swaps
    /// these values when the user changes sheets.
    scroll_x: f64,
    scroll_y: f64,
}

impl Sheet {
    fn new(number: usize) -> Self {
        Self {
            number,
            cells: HashMap::new(),
            selected_col: 0,
            selected_row: 0,
            scroll_x: 0.,
            scroll_y: 0.,
        }
    }
}

fn save_scroll(sheet: &mut Sheet, scroll: &SheetScroll) {
    let (x, y, _, _) = scroll.origin();
    sheet.scroll_x = x;
    sheet.scroll_y = y;
}

fn load_scroll(sheet: &Sheet, scroll: &SheetScroll) {
    scroll.set_position(sheet.scroll_x, sheet.scroll_y);
}

/// Keeps the scroll that belongs to the sheet being left, then shows `index`.
fn activate_sheet(sheets: &mut [Sheet], active: &mut usize, index: usize, scroll: &SheetScroll) -> bool {
    if index == *active || index >= sheets.len() {
        return false;
    }
    save_scroll(&mut sheets[*active], scroll);
    *active = index;
    load_scroll(&sheets[*active], scroll);
    true
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RibbonTab {
    Home,
    Insert,
    PageLayout,
    Formulas,
    Data,
    Review,
    View,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CommandId {
    Paste,
    Cut,
    Copy,
    ToggleBold,
    ToggleItalic,
    ToggleUnderline,
    Align(Align),
    ToggleFormulaBar,
    ToggleGridlines,
    ToggleHeadings,
    SetLocale(Locale),
    AddSheet,
    Unavailable,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Notice {
    Ready,
    Unavailable,
}

struct Item {
    id: &'static str,
    label: Message,
    command: CommandId,
}

struct Group {
    title: Message,
    items: &'static [Item],
}

const HOME: &[Group] = &[
    Group {
        title: Message::Clipboard,
        items: &[
            Item { id: "paste", label: Message::Paste, command: CommandId::Paste },
            Item { id: "cut", label: Message::Cut, command: CommandId::Cut },
            Item { id: "copy", label: Message::Copy, command: CommandId::Copy },
        ],
    },
    Group {
        title: Message::Font,
        items: &[
            Item { id: "bold", label: Message::Bold, command: CommandId::ToggleBold },
            Item { id: "italic", label: Message::Italic, command: CommandId::ToggleItalic },
            Item { id: "underline", label: Message::Underline, command: CommandId::ToggleUnderline },
        ],
    },
    Group {
        title: Message::Alignment,
        items: &[
            Item { id: "align-left", label: Message::AlignLeft, command: CommandId::Align(Align::Left) },
            Item { id: "align-center", label: Message::Center, command: CommandId::Align(Align::Center) },
            Item { id: "align-right", label: Message::AlignRight, command: CommandId::Align(Align::Right) },
        ],
    },
    Group {
        title: Message::Number,
        items: &[
            Item { id: "general", label: Message::General, command: CommandId::Unavailable },
            Item { id: "percent", label: Message::Percent, command: CommandId::Unavailable },
            Item { id: "currency", label: Message::Currency, command: CommandId::Unavailable },
        ],
    },
];

const INSERT: &[Group] = &[
    Group {
        title: Message::Tables,
        items: &[Item { id: "tables", label: Message::Tables, command: CommandId::Unavailable }],
    },
    Group {
        title: Message::Illustrations,
        items: &[
            Item { id: "pictures", label: Message::Pictures, command: CommandId::Unavailable },
            Item { id: "shapes", label: Message::Shapes, command: CommandId::Unavailable },
            Item { id: "charts", label: Message::Charts, command: CommandId::Unavailable },
        ],
    },
];

const PAGE_LAYOUT: &[Group] = &[
    Group {
        title: Message::Themes,
        items: &[Item { id: "themes", label: Message::Themes, command: CommandId::Unavailable }],
    },
    Group {
        title: Message::PageSetup,
        items: &[
            Item { id: "margins", label: Message::Margins, command: CommandId::Unavailable },
            Item { id: "orientation", label: Message::Orientation, command: CommandId::Unavailable },
            Item { id: "size", label: Message::Size, command: CommandId::Unavailable },
        ],
    },
];

const FORMULAS: &[Group] = &[Group {
    title: Message::FunctionLibrary,
    items: &[
        Item { id: "insert-function", label: Message::InsertFunction, command: CommandId::Unavailable },
        Item { id: "autosum", label: Message::AutoSum, command: CommandId::Unavailable },
        Item { id: "recently-used", label: Message::RecentlyUsed, command: CommandId::Unavailable },
    ],
}];

const DATA: &[Group] = &[
    Group {
        title: Message::SortAndFilter,
        items: &[
            Item { id: "sort", label: Message::Sort, command: CommandId::Unavailable },
            Item { id: "filter", label: Message::Filter, command: CommandId::Unavailable },
        ],
    },
    Group {
        title: Message::DataTools,
        items: &[Item { id: "text-to-columns", label: Message::TextToColumns, command: CommandId::Unavailable }],
    },
];

const REVIEW: &[Group] = &[
    Group {
        title: Message::Proofing,
        items: &[Item { id: "spelling", label: Message::Spelling, command: CommandId::Unavailable }],
    },
    Group {
        title: Message::Comments,
        items: &[Item { id: "new-comment", label: Message::NewComment, command: CommandId::Unavailable }],
    },
];

const VIEW: &[Group] = &[
    Group {
        title: Message::WorkbookViews,
        items: &[
            Item { id: "normal", label: Message::Normal, command: CommandId::Unavailable },
            Item { id: "page-break", label: Message::PageBreakPreview, command: CommandId::Unavailable },
            Item { id: "page-layout-view", label: Message::PageLayoutView, command: CommandId::Unavailable },
        ],
    },
    Group {
        title: Message::Show,
        items: &[
            Item { id: "formula-bar", label: Message::FormulaBar, command: CommandId::ToggleFormulaBar },
            Item { id: "gridlines", label: Message::Gridlines, command: CommandId::ToggleGridlines },
            Item { id: "headings", label: Message::Headings, command: CommandId::ToggleHeadings },
        ],
    },
    Group {
        title: Message::Zoom,
        items: &[Item { id: "zoom", label: Message::Zoom, command: CommandId::Unavailable }],
    },
    Group {
        title: Message::Language,
        items: &[
            Item { id: "locale-en", label: Message::English, command: CommandId::SetLocale(Locale::English) },
            Item { id: "locale-es", label: Message::Spanish, command: CommandId::SetLocale(Locale::Spanish) },
        ],
    },
];

fn groups(tab: RibbonTab) -> &'static [Group] {
    match tab {
        RibbonTab::Home => HOME,
        RibbonTab::Insert => INSERT,
        RibbonTab::PageLayout => PAGE_LAYOUT,
        RibbonTab::Formulas => FORMULAS,
        RibbonTab::Data => DATA,
        RibbonTab::Review => REVIEW,
        RibbonTab::View => VIEW,
    }
}

struct VisibleWindow {
    col_start: usize,
    row_start: usize,
    col_count: usize,
    row_count: usize,
    /// Pixels of the first visible column already scrolled past the left edge.
    col_slip: f32,
    /// Pixels of the first visible row already scrolled past the top edge.
    row_slip: f32,
}

fn content_px(count: usize, cell: f64) -> f64 {
    count as f64 * cell
}

/// Largest scroll that still keeps the last cell inside the viewport.
fn clamp_scroll(scroll: f64, content: f64, viewport: f64) -> f64 {
    scroll.clamp(0., (content - viewport).max(0.))
}

/// Scrollbar range for one axis, in pixels.
///
/// On a blank sheet Excel does not map the thumb onto all 1,048,576 rows. The
/// range is the current position plus a few screens, and it shrinks again when
/// the user scrolls back. The wheel can still walk to the real sheet limit one
/// pixel at a time; only the thumb uses this range. At that limit the range is
/// the whole axis.
fn scroll_extent(position: f64, viewport: f64, cell: f64, limit: usize) -> f64 {
    let page = (viewport / cell).ceil().max(1.);
    let index = position / cell;
    let cells = (index + page * (1. + SCROLL_RUNWAY))
        .max(page * SCROLL_MIN_PAGES)
        .min(limit as f64)
        .max(index + page)
        .min(limit as f64);
    cells * cell
}

/// One axis of the visible window. `scroll` grows as the user moves toward
/// later cells. The result slides by a fraction of a cell, then drops the cell
/// that left and builds the next one.
fn visible_span(scroll: f64, viewport: f64, cell: f64, limit: usize) -> (usize, usize, f32) {
    let scroll = clamp_scroll(scroll, content_px(limit, cell), viewport);
    let start = ((scroll / cell).floor() as usize).min(limit.saturating_sub(1));
    let count = ((viewport / cell).ceil() as usize + OVERSCAN)
        .max(1)
        .min(limit - start);
    let slip = (scroll - start as f64 * cell) as f32;
    (start, count, slip)
}

/// `scroll_x` and `scroll_y` are how far the sheet has moved, in pixels, growing
/// as the user scrolls right and down. `view_w` and `view_h` are the viewport.
fn visible_window(scroll_x: f64, scroll_y: f64, view_w: f64, view_h: f64) -> VisibleWindow {
    let (col_start, col_count, col_slip) =
        visible_span(scroll_x, view_w, CELL_WIDTH as f64, SHEET_COLUMNS);
    let (row_start, row_count, row_slip) =
        visible_span(scroll_y, view_h, CELL_HEIGHT as f64, SHEET_ROWS);
    VisibleWindow {
        col_start,
        row_start,
        col_count,
        row_count,
        col_slip,
        row_slip,
    }
}

/// Pixel offset of the sheet. The viewport clips a few cells and shifts them by
/// the leftover pixels, so the wheel, trackpad, and scrollbar reveal cells one
/// step at a time instead of sliding a canvas the size of the whole sheet.
#[derive(Clone)]
struct SheetScroll(Rc<RefCell<SheetScrollState>>);

struct SheetScrollState {
    x: f64,
    y: f64,
    view_w: f64,
    view_h: f64,
    origin_x: f32,
    origin_y: f32,
    /// False until the grid reports its real bounds. The bars stay hidden until then.
    placed: bool,
    /// Range captured when a thumb drag starts. Held still so the thumb does not
    /// resize under the pointer. Cleared on release.
    frozen_x: Option<f64>,
    frozen_y: Option<f64>,
    /// A wheel burst updates the position on every event and redraws once.
    frame_queued: bool,
}

impl SheetScroll {
    fn new() -> Self {
        Self(Rc::new(RefCell::new(SheetScrollState {
            x: 0.,
            y: 0.,
            view_w: CELL_WIDTH as f64 * 16.,
            view_h: CELL_HEIGHT as f64 * 32.,
            origin_x: 0.,
            origin_y: 0.,
            placed: false,
            frozen_x: None,
            frozen_y: None,
            frame_queued: false,
        })))
    }

    /// True the first time a redraw is requested. Later callers share that frame.
    fn queue_frame(&self) -> bool {
        let mut state = self.0.borrow_mut();
        if state.frame_queued {
            return false;
        }
        state.frame_queued = true;
        true
    }

    fn clear_frame(&self) {
        self.0.borrow_mut().frame_queued = false;
    }

    fn origin(&self) -> (f64, f64, f64, f64) {
        let state = self.0.borrow();
        (state.x, state.y, state.view_w, state.view_h)
    }

    /// `dx` and `dy` are positive when the sheet moves toward later columns and rows.
    fn scroll_by(&self, dx: f64, dy: f64) -> bool {
        if dx == 0. && dy == 0. {
            return false;
        }
        let mut state = self.0.borrow_mut();
        let x = clamp_scroll(
            state.x + dx,
            content_px(SHEET_COLUMNS, CELL_WIDTH as f64),
            state.view_w,
        );
        let y = clamp_scroll(
            state.y + dy,
            content_px(SHEET_ROWS, CELL_HEIGHT as f64),
            state.view_h,
        );
        let changed = x != state.x || y != state.y;
        state.x = x;
        state.y = y;
        changed
    }

    fn set_viewport(&self, bounds: Bounds<Pixels>) -> bool {
        let view_w = f64::from(bounds.size.width.as_f32());
        let view_h = f64::from(bounds.size.height.as_f32());
        if view_w < CELL_WIDTH as f64 || view_h < CELL_HEIGHT as f64 {
            return false;
        }
        let origin_x = bounds.origin.x.as_f32();
        let origin_y = bounds.origin.y.as_f32();
        let mut state = self.0.borrow_mut();
        let same = state.placed
            && (state.view_w - view_w).abs() < 0.5
            && (state.view_h - view_h).abs() < 0.5
            && (state.origin_x - origin_x).abs() < 0.5
            && (state.origin_y - origin_y).abs() < 0.5;
        if same {
            return false;
        }
        state.view_w = view_w;
        state.view_h = view_h;
        state.origin_x = origin_x;
        state.origin_y = origin_y;
        state.placed = true;
        state.x = clamp_scroll(state.x, content_px(SHEET_COLUMNS, CELL_WIDTH as f64), view_w);
        state.y = clamp_scroll(state.y, content_px(SHEET_ROWS, CELL_HEIGHT as f64), view_h);
        true
    }

    fn apply_wheel(&self, event: &ScrollEvent) -> bool {
        let (dx, dy) = match event.delta {
            // Scrolling toward later cells is reported as a negative delta.
            ScrollDelta::Pixels(delta) => (delta.x.as_f32() as f64, delta.y.as_f32() as f64),
            ScrollDelta::Lines(delta) => (
                f64::from(delta.x) * CELL_WIDTH as f64,
                f64::from(delta.y) * CELL_HEIGHT as f64,
            ),
        };
        self.scroll_by(-dx, -dy)
    }

    fn set_position(&self, x: f64, y: f64) {
        let mut state = self.0.borrow_mut();
        state.x = clamp_scroll(x, content_px(SHEET_COLUMNS, CELL_WIDTH as f64), state.view_w);
        state.y = clamp_scroll(y, content_px(SHEET_ROWS, CELL_HEIGHT as f64), state.view_h);
        // A sheet change is not a drag. The next thumb uses the new position.
        state.frozen_x = None;
        state.frozen_y = None;
    }
}

impl ScrollbarHandle for SheetScroll {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        let state = self.0.borrow();
        if !state.placed {
            return Bounds {
                origin: point(px(0.), px(0.)),
                size: size(px(0.), px(0.)),
            };
        }
        Bounds {
            origin: point(px(state.origin_x), px(state.origin_y)),
            size: size(px(state.view_w as f32), px(state.view_h as f32)),
        }
    }

    fn offset(&self) -> Point<Pixels> {
        let (x, y, _, _) = self.origin();
        point(px(-(x as f32)), px(-(y as f32)))
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        let current = self.offset();
        let mut state = self.0.borrow_mut();
        // A horizontal drag must not rewrite the vertical position: the f32
        // offset would throw away the pixel-accurate f64 the wheel accumulated.
        if offset.x != current.x {
            let extent = state.frozen_x.unwrap_or_else(|| {
                scroll_extent(state.x, state.view_w, CELL_WIDTH as f64, SHEET_COLUMNS)
            });
            state.x = clamp_scroll(
                -f64::from(offset.x.as_f32()),
                extent.min(content_px(SHEET_COLUMNS, CELL_WIDTH as f64)),
                state.view_w,
            );
        }
        if offset.y != current.y {
            let extent = state.frozen_y.unwrap_or_else(|| {
                scroll_extent(state.y, state.view_h, CELL_HEIGHT as f64, SHEET_ROWS)
            });
            state.y = clamp_scroll(
                -f64::from(offset.y.as_f32()),
                extent.min(content_px(SHEET_ROWS, CELL_HEIGHT as f64)),
                state.view_h,
            );
        }
    }

    fn content_size(&self) -> Size<Pixels> {
        let state = self.0.borrow();
        let width = state.frozen_x.unwrap_or_else(|| {
            scroll_extent(state.x, state.view_w, CELL_WIDTH as f64, SHEET_COLUMNS)
        });
        let height = state.frozen_y.unwrap_or_else(|| {
            scroll_extent(state.y, state.view_h, CELL_HEIGHT as f64, SHEET_ROWS)
        });
        size(px(width as f32), px(height as f32))
    }

    fn start_drag(&self) {
        let mut state = self.0.borrow_mut();
        let frozen_x = scroll_extent(state.x, state.view_w, CELL_WIDTH as f64, SHEET_COLUMNS);
        let frozen_y = scroll_extent(state.y, state.view_h, CELL_HEIGHT as f64, SHEET_ROWS);
        state.frozen_x = Some(frozen_x);
        state.frozen_y = Some(frozen_y);
    }

    fn end_drag(&self) {
        let mut state = self.0.borrow_mut();
        state.frozen_x = None;
        state.frozen_y = None;
    }
}

fn column_name(index: usize) -> String {
    let mut n = index + 1;
    let mut letters = Vec::new();
    while n > 0 {
        n -= 1;
        letters.push((b'A' + (n % 26) as u8) as char);
        n /= 26;
    }
    letters.iter().rev().collect()
}

fn cell_address(col: usize, row: usize) -> String {
    format!("{}{}", column_name(col), row + 1)
}

/// Parse an A1 address. Letters are the column, the trailing number is the row.
fn parse_cell_address(input: &str) -> Option<(usize, usize)> {
    let text = input.trim();
    if text.is_empty() {
        return None;
    }
    let split = text
        .char_indices()
        .find(|(_, ch)| ch.is_ascii_digit())
        .map(|(index, _)| index)?;
    if split == 0 {
        return None;
    }
    let (letters, digits) = text.split_at(split);
    if !letters.chars().all(|ch| ch.is_ascii_alphabetic())
        || !digits.chars().all(|ch| ch.is_ascii_digit())
    {
        return None;
    }
    let mut col = 0usize;
    for ch in letters.chars() {
        let value = (ch.to_ascii_uppercase() as u8 - b'A' + 1) as usize;
        col = col.checked_mul(26)?.checked_add(value)?;
    }
    let col = col.checked_sub(1)?;
    let row = digits.parse::<usize>().ok()?.checked_sub(1)?;
    if col >= SHEET_COLUMNS || row >= SHEET_ROWS {
        return None;
    }
    Some((col, row))
}

fn typed_text(event: &KeyDownEvent) -> Option<String> {
    let modifiers = &event.keystroke.modifiers;
    if modifiers.control || modifiers.alt || modifiers.platform {
        return None;
    }
    let text = event.keystroke.key_char.as_deref()?;
    if text.is_empty() || text.chars().any(char::is_control) {
        return None;
    }
    Some(text.to_string())
}

struct SpreadsheetApp {
    locale: Locale,
    ribbon: RibbonTab,
    backstage: bool,
    show_formula_bar: bool,
    show_gridlines: bool,
    show_headings: bool,
    notice: Notice,
    sheets: Vec<Sheet>,
    active_sheet: usize,
    next_sheet_number: usize,
    clipboard: Option<Cell>,
    cut_from: Option<(usize, usize, usize)>,
    formula: Entity<InputState>,
    name_box: Entity<InputState>,
    sheet_scroll: SheetScroll,
    grid_focus: FocusHandle,
    editing: bool,
    edit_snapshot: String,
    focus_grid: bool,
    focus_editor: bool,
    _subscriptions: Vec<Subscription>,
}

impl SpreadsheetApp {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let locale = initial_locale();
        let formula = cx.new(|cx| {
            InputState::new(window, cx).placeholder(text(locale, Message::FormulaPlaceholder))
        });
        let name_box = cx.new(|cx| InputState::new(window, cx));
        name_box.update(cx, |state, cx| {
            state.set_value("A1", window, cx);
        });
        let formula_subscription = cx.subscribe_in(&formula, window, |this, input, event, window, cx| {
            match event {
                InputEvent::Focus => {
                    if !this.editing {
                        this.begin_edit(None, window, cx);
                    }
                }
                InputEvent::Change => {
                    if this.editing {
                        let value = input.read(cx).value().to_string();
                        this.set_selected_text(value);
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { shift, .. } => {
                    this.commit_edit(window, cx);
                    this.move_selection(0, if *shift { -1 } else { 1 }, window, cx);
                }
                InputEvent::Blur => {}
            }
        });
        let name_subscription = cx.subscribe_in(&name_box, window, |this, _, event, window, cx| {
            match event {
                InputEvent::PressEnter { .. } | InputEvent::Blur => {
                    this.jump_from_name_box(window, cx);
                }
                _ => {}
            }
        });
        // The window root binds Tab to focus traversal and handles that action
        // before key listeners run. Stop Tab here so the sheet can move the
        // selection instead. The name box keeps Tab for leaving the field.
        let window_handle = window.window_handle();
        let tab_entity = cx.entity();
        let tab_subscription = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() != window_handle {
                return;
            }
            if event.keystroke.key != "tab" {
                return;
            }
            let modifiers = event.keystroke.modifiers;
            if modifiers.control || modifiers.alt || modifiers.platform {
                return;
            }
            let owns_tab = tab_entity.read(cx).owns_tab(window, cx);
            if owns_tab {
                cx.stop_propagation();
            }
        });
        let app = Self {
            locale,
            ribbon: RibbonTab::Home,
            backstage: false,
            show_formula_bar: true,
            show_gridlines: true,
            show_headings: true,
            notice: Notice::Ready,
            sheets: vec![Sheet::new(1)],
            active_sheet: 0,
            next_sheet_number: 2,
            clipboard: None,
            cut_from: None,
            formula,
            name_box,
            sheet_scroll: SheetScroll::new(),
            grid_focus: cx.focus_handle(),
            editing: false,
            edit_snapshot: String::new(),
            focus_grid: true,
            focus_editor: false,
            _subscriptions: vec![formula_subscription, name_subscription, tab_subscription],
        };
        window.set_window_title(text(locale, Message::WindowTitle));
        app
    }

    fn selection(&self) -> (usize, usize) {
        let sheet = &self.sheets[self.active_sheet];
        (sheet.selected_col, sheet.selected_row)
    }

    fn selected_cell(&self) -> Cell {
        let (col, row) = self.selection();
        self.sheets[self.active_sheet]
            .cells
            .get(&(col, row))
            .cloned()
            .unwrap_or_default()
    }

    fn update_selected(&mut self, edit: impl FnOnce(&mut Cell)) {
        let (col, row) = self.selection();
        let sheet = &mut self.sheets[self.active_sheet];
        let mut cell = sheet.cells.get(&(col, row)).cloned().unwrap_or_default();
        edit(&mut cell);
        if cell.is_blank() {
            sheet.cells.remove(&(col, row));
        } else {
            sheet.cells.insert((col, row), cell);
        }
    }

    fn set_selected_text(&mut self, text: String) {
        self.update_selected(|cell| cell.text = text);
    }

    fn write_formula_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.selected_cell().text;
        self.formula.update(cx, |state, cx| {
            state.set_value(text, window, cx);
        });
        self.sync_name_box(window, cx);
    }

    fn sync_name_box(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (col, row) = self.selection();
        let address = cell_address(col, row);
        self.name_box.update(cx, |state, cx| {
            state.set_value(address, window, cx);
        });
    }

    fn select(&mut self, col: usize, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing {
            self.commit_edit(window, cx);
        }
        let col = col.min(SHEET_COLUMNS - 1);
        let row = row.min(SHEET_ROWS - 1);
        let sheet = &mut self.sheets[self.active_sheet];
        sheet.selected_col = col;
        sheet.selected_row = row;
        self.notice = Notice::Ready;
        self.write_formula_bar(window, cx);
        self.reveal_selection();
        self.focus_grid = true;
        cx.notify();
    }

    fn begin_edit(&mut self, replacement: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editing {
            self.edit_snapshot = self.selected_cell().text;
            self.editing = true;
        }
        if let Some(text) = replacement {
            self.set_selected_text(text.clone());
            self.formula.update(cx, |state, cx| {
                state.set_value(text, window, cx);
            });
        }
        self.focus_editor = true;
        self.focus_grid = false;
        cx.notify();
    }

    fn commit_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editing {
            return;
        }
        let value = self.formula.read(cx).value().to_string();
        self.set_selected_text(value);
        self.editing = false;
        self.edit_snapshot.clear();
        self.write_formula_bar(window, cx);
        cx.notify();
    }

    fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editing {
            self.focus_grid = true;
            cx.notify();
            return;
        }
        let snapshot = self.edit_snapshot.clone();
        self.set_selected_text(snapshot);
        self.editing = false;
        self.edit_snapshot.clear();
        self.write_formula_bar(window, cx);
        self.focus_grid = true;
        self.focus_editor = false;
        cx.notify();
    }

    fn move_selection(&mut self, dcol: isize, drow: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing {
            self.commit_edit(window, cx);
        }
        let (col, row) = self.selection();
        let next_col = col.saturating_add_signed(dcol).min(SHEET_COLUMNS - 1);
        let next_row = row.saturating_add_signed(drow).min(SHEET_ROWS - 1);
        self.select(next_col, next_row, window, cx);
    }

    fn reveal_selection(&self) {
        let (col, row) = self.selection();
        let (scroll_x, scroll_y, view_w, view_h) = self.sheet_scroll.origin();
        if view_w < 1. || view_h < 1. {
            return;
        }
        let left = col as f64 * CELL_WIDTH as f64;
        let top = row as f64 * CELL_HEIGHT as f64;
        let right = left + CELL_WIDTH as f64;
        let bottom = top + CELL_HEIGHT as f64;
        let mut dx = 0.;
        let mut dy = 0.;
        if left < scroll_x {
            dx = left - scroll_x;
        } else if right > scroll_x + view_w {
            dx = right - (scroll_x + view_w);
        }
        if top < scroll_y {
            dy = top - scroll_y;
        } else if bottom > scroll_y + view_h {
            dy = bottom - (scroll_y + view_h);
        }
        if dx != 0. || dy != 0. {
            self.sheet_scroll.scroll_by(dx, dy);
        }
    }

    fn owns_tab(&self, window: &Window, cx: &App) -> bool {
        !self.backstage && !self.name_box.focus_handle(cx).is_focused(window)
    }

    fn jump_from_name_box(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.name_box.read(cx).value().to_string();
        if let Some((col, row)) = parse_cell_address(&typed) {
            self.select(col, row, window, cx);
        } else {
            self.sync_name_box(window, cx);
            self.focus_grid = true;
            cx.notify();
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.backstage {
            return;
        }
        let key = event.keystroke.key.as_str();
        let name_focused = self.name_box.focus_handle(cx).is_focused(window);
        let formula_focused = self.formula.focus_handle(cx).is_focused(window);

        if key == "escape" {
            if name_focused {
                self.sync_name_box(window, cx);
                self.focus_grid = true;
                cx.notify();
            } else {
                self.cancel_edit(window, cx);
            }
            cx.stop_propagation();
            return;
        }

        if name_focused {
            if key == "enter" {
                self.jump_from_name_box(window, cx);
                cx.stop_propagation();
            }
            return;
        }

        // The formula field already emits PressEnter. Handling Enter here as
        // well would move the selection twice.
        if key == "enter" && !formula_focused {
            self.commit_edit(window, cx);
            let delta = if event.keystroke.modifiers.shift { -1 } else { 1 };
            self.move_selection(0, delta, window, cx);
            cx.stop_propagation();
            return;
        }
        if key == "tab" || key == "Tab" {
            self.commit_edit(window, cx);
            let delta = if event.keystroke.modifiers.shift { -1 } else { 1 };
            self.move_selection(delta, 0, window, cx);
            cx.stop_propagation();
            return;
        }

        // Keys typed before the editor receives focus would otherwise be lost.
        if self.editing && !formula_focused {
            if let Some(text) = typed_text(event) {
                let mut value = self.formula.read(cx).value().to_string();
                value.push_str(&text);
                self.set_selected_text(value.clone());
                self.formula.update(cx, |state, cx| {
                    state.set_value(value, window, cx);
                });
                cx.notify();
                cx.stop_propagation();
            }
            return;
        }

        // While the formula field has focus, arrows and typing stay in the field.
        if formula_focused {
            return;
        }

        match key {
            "left" => self.move_selection(-1, 0, window, cx),
            "right" => self.move_selection(1, 0, window, cx),
            "up" => self.move_selection(0, -1, window, cx),
            "down" => self.move_selection(0, 1, window, cx),
            _ => {
                if let Some(text) = typed_text(event) {
                    self.begin_edit(Some(text), window, cx);
                    cx.stop_propagation();
                }
                return;
            }
        }
        cx.stop_propagation();
    }

    fn apply(&mut self, command: CommandId, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            CommandId::Paste => self.paste(window, cx),
            CommandId::Cut => {
                let (col, row) = self.selection();
                self.clipboard = Some(self.selected_cell());
                self.cut_from = Some((self.active_sheet, col, row));
                self.notice = Notice::Ready;
            }
            CommandId::Copy => {
                self.clipboard = Some(self.selected_cell());
                self.cut_from = None;
                self.notice = Notice::Ready;
            }
            CommandId::ToggleBold => self.update_selected(|cell| cell.bold = !cell.bold),
            CommandId::ToggleItalic => self.update_selected(|cell| cell.italic = !cell.italic),
            CommandId::ToggleUnderline => self.update_selected(|cell| cell.underline = !cell.underline),
            CommandId::Align(align) => self.update_selected(|cell| cell.align = align),
            CommandId::ToggleFormulaBar => {
                self.show_formula_bar = !self.show_formula_bar;
                if self.editing {
                    self.focus_editor = true;
                } else {
                    self.focus_grid = true;
                }
            }
            CommandId::ToggleGridlines => self.show_gridlines = !self.show_gridlines,
            CommandId::ToggleHeadings => self.show_headings = !self.show_headings,
            CommandId::SetLocale(locale) => self.set_locale(locale, window, cx),
            CommandId::AddSheet => self.add_sheet(window, cx),
            CommandId::Unavailable => self.notice = Notice::Unavailable,
        }
        cx.notify();
    }

    fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing {
            self.commit_edit(window, cx);
        }
        let Some(cell) = self.clipboard.clone() else {
            self.notice = Notice::Unavailable;
            return;
        };
        let (col, row) = self.selection();
        if let Some((sheet, cut_col, cut_row)) = self.cut_from.take() {
            let same_cell = sheet == self.active_sheet && cut_col == col && cut_row == row;
            if !same_cell {
                self.sheets[sheet].cells.remove(&(cut_col, cut_row));
            }
        }
        if cell.is_blank() {
            self.sheets[self.active_sheet].cells.remove(&(col, row));
        } else {
            self.sheets[self.active_sheet].cells.insert((col, row), cell);
        }
        self.notice = Notice::Ready;
        self.write_formula_bar(window, cx);
    }

    fn set_locale(&mut self, locale: Locale, window: &mut Window, cx: &mut Context<Self>) {
        self.locale = locale;
        self.notice = Notice::Ready;
        window.set_window_title(text(locale, Message::WindowTitle));
        self.formula.update(cx, |state, cx| {
            state.set_placeholder(text(locale, Message::FormulaPlaceholder), window, cx);
        });
    }

    fn add_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing {
            self.commit_edit(window, cx);
        }
        let number = self.next_sheet_number;
        self.next_sheet_number += 1;
        self.sheets.push(Sheet::new(number));
        let index = self.sheets.len() - 1;
        activate_sheet(
            &mut self.sheets,
            &mut self.active_sheet,
            index,
            &self.sheet_scroll,
        );
        self.backstage = false;
        self.select(0, 0, window, cx);
    }

    fn open_sheet(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.sheets.len() {
            return;
        }
        if self.editing {
            self.commit_edit(window, cx);
        }
        activate_sheet(
            &mut self.sheets,
            &mut self.active_sheet,
            index,
            &self.sheet_scroll,
        );
        let (col, row) = self.selection();
        self.select(col, row, window, cx);
    }

    fn command_active(&self, command: CommandId) -> bool {
        let cell = self.selected_cell();
        match command {
            CommandId::ToggleBold => cell.bold,
            CommandId::ToggleItalic => cell.italic,
            CommandId::ToggleUnderline => cell.underline,
            CommandId::Align(align) => cell.align == align,
            CommandId::ToggleFormulaBar => self.show_formula_bar,
            CommandId::ToggleGridlines => self.show_gridlines,
            CommandId::ToggleHeadings => self.show_headings,
            CommandId::SetLocale(locale) => self.locale == locale,
            _ => false,
        }
    }

    fn sheet_label(&self, number: usize) -> String {
        format!("{} {}", text(self.locale, Message::Sheet), number)
    }

    fn notice_text(&self) -> &'static str {
        match self.notice {
            Notice::Ready => text(self.locale, Message::Ready),
            Notice::Unavailable => text(self.locale, Message::Unavailable),
        }
    }
}

impl Render for SpreadsheetApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.focus_editor {
            self.focus_editor = false;
            let handle = self.formula.focus_handle(cx);
            window.on_next_frame(move |window, cx| {
                window.focus(&handle, cx);
            });
        } else if self.focus_grid {
            self.focus_grid = false;
            let handle = self.grid_focus.clone();
            window.on_next_frame(move |window, cx| {
                window.focus(&handle, cx);
            });
        }
        let locale = self.locale;
        let entity = cx.entity();
        div()
            .id("cifra")
            .track_focus(&self.grid_focus)
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(CANVAS))
            .text_color(rgb(INK))
            .text_size(px(12.))
            .capture_key_down({
                let entity = entity.clone();
                move |event, window, cx| {
                    entity.update(cx, |this, cx| {
                        this.on_key(event, window, cx);
                    });
                }
            })
            .child(div().h(px(3.)).w_full().bg(rgb(GREEN)))
            .child(self.tab_strip(cx))
            .child(self.body(cx))
            .child(self.status_bar(locale, cx))
    }
}

impl SpreadsheetApp {
    fn tab_strip(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let locale = self.locale;
        let backstage = self.backstage;
        let ribbon = self.ribbon;

        div()
            .h(px(34.))
            .flex()
            .items_end()
            .bg(rgb(CANVAS))
            .px_2()
            .gap(px(2.))
            .child(self.file_tab(locale, backstage, entity.clone()))
            .children(
                [
                    (RibbonTab::Home, Message::Home),
                    (RibbonTab::Insert, Message::Insert),
                    (RibbonTab::PageLayout, Message::PageLayout),
                    (RibbonTab::Formulas, Message::Formulas),
                    (RibbonTab::Data, Message::Data),
                    (RibbonTab::Review, Message::Review),
                    (RibbonTab::View, Message::View),
                ]
                .map(|(tab, label)| {
                    let selected = !backstage && ribbon == tab;
                    let entity = entity.clone();
                    div()
                        .id(label_id(label))
                        .h(px(30.))
                        .px(px(12.))
                        .flex()
                        .items_center()
                        .rounded_tl(px(4.))
                        .rounded_tr(px(4.))
                        .text_size(px(13.))
                        .bg(if selected { rgb(WHITE) } else { rgb(CANVAS) })
                        .text_color(if selected { rgb(GREEN) } else { rgb(INK) })
                        .hover(|style| style.bg(rgb(if selected { WHITE } else { HOVER })))
                        .child(text(locale, label))
                        .on_click(move |_, window, cx| {
                            entity.update(cx, |this, cx| {
                                this.backstage = false;
                                this.ribbon = tab;
                                this.notice = Notice::Ready;
                                cx.notify();
                            });
                            window.refresh();
                        })
                }),
            )
    }

    fn file_tab(&self, locale: Locale, backstage: bool, entity: Entity<Self>) -> impl IntoElement {
        div()
            .id("file-tab")
            .h(px(30.))
            .px(px(16.))
            .flex()
            .items_center()
            .rounded_tl(px(4.))
            .rounded_tr(px(4.))
            .text_size(px(13.))
            .bg(rgb(if backstage { GREEN_DARK } else { GREEN }))
            .text_color(rgb(WHITE))
            .child(text(locale, Message::File))
            .on_click(move |_, window, cx| {
                entity.update(cx, |this, cx| {
                    this.backstage = true;
                    this.notice = Notice::Ready;
                    cx.notify();
                });
                window.refresh();
            })
    }

    fn body(&self, cx: &mut Context<Self>) -> impl IntoElement {
        if self.backstage {
            return self.backstage_view(cx).into_any_element();
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .bg(rgb(WHITE))
            .child(self.ribbon_view(cx))
            .when(self.show_formula_bar, |this| this.child(self.formula_bar(cx)))
            .child(self.grid(cx))
            .child(self.sheet_tabs(cx))
            .into_any_element()
    }

    fn backstage_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let locale = self.locale;
        let commands = [
            (Message::New, "file-new"),
            (Message::Open, "file-open"),
            (Message::Save, "file-save"),
            (Message::SaveAs, "file-save-as"),
            (Message::Print, "file-print"),
            (Message::Close, "file-close"),
        ];

        div()
            .flex()
            .flex_1()
            .min_h(px(0.))
            .child(
                div()
                    .w(px(240.))
                    .h_full()
                    .bg(rgb(GREEN))
                    .flex()
                    .flex_col()
                    .pt(px(8.))
                    .child(backstage_item(
                        "file-back",
                        format!("←  {}", text(locale, Message::Back)),
                        true,
                        entity.clone(),
                        CommandId::Unavailable,
                        true,
                    ))
                    .children(commands.map(|(label, id)| {
                        backstage_item(
                            id,
                            text(locale, label).to_string(),
                            false,
                            entity.clone(),
                            CommandId::Unavailable,
                            false,
                        )
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .bg(rgb(WHITE))
                    .p(px(28.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(28.))
                            .child(text(locale, Message::File)),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .text_color(rgb(MUTED))
                            .child(text(locale, Message::WindowTitle)),
                    ),
            )
    }

    fn ribbon_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let locale = self.locale;
        div()
            .id("ribbon")
            .h(px(92.))
            .w_full()
            .bg(rgb(WHITE))
            .border_b_1()
            .border_color(rgb(LINE))
            .overflow_x_scrollbar()
            .child(
                div()
                    .h_full()
                    .flex()
                    .items_stretch()
                    .children(groups(self.ribbon).iter().map(|group| {
                        self.ribbon_group(group, locale, entity.clone())
                    })),
            )
    }

    fn ribbon_group(&self, group: &Group, locale: Locale, entity: Entity<Self>) -> impl IntoElement {
        div()
            .h_full()
            .flex()
            .flex_col()
            .px(px(8.))
            .border_r_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .children(group.items.iter().map(|item| {
                        self.ribbon_button(item, locale, entity.clone())
                    })),
            )
            .child(
                div()
                    .h(px(18.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.))
                    .text_color(rgb(MUTED))
                    .child(text(locale, group.title)),
            )
    }

    fn ribbon_button(&self, item: &Item, locale: Locale, entity: Entity<Self>) -> impl IntoElement {
        let command = item.command;
        let unavailable = command == CommandId::Unavailable;
        let active = !unavailable && self.command_active(command);
        let button = div()
            .id(item.id)
            .h(px(26.))
            .px(px(8.))
            .flex()
            .items_center()
            .rounded(px(4.))
            .text_size(px(12.))
            .whitespace_nowrap()
            .bg(rgb(if active { ACTIVE } else { WHITE }))
            .text_color(rgb(if unavailable { DISABLED } else { INK }))
            .child(text(locale, item.label));
        if unavailable {
            button
        } else {
            button
                .hover(|style| style.bg(rgb(if active { 0xc6e0cc } else { HOVER })))
                .on_click(move |_, window, cx| {
                    entity.update(cx, |this, cx| {
                        this.apply(command, window, cx);
                    });
                    window.refresh();
                })
        }
    }

    fn formula_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let locale = self.locale;
        let entity = cx.entity();
        let editing = self.editing;
        div()
            .h(px(36.))
            .flex()
            .items_center()
            .gap(px(6.))
            .px_2()
            .bg(rgb(CANVAS))
            .border_b_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .id("name-box")
                    .w(px(108.))
                    .h(px(26.))
                    .flex()
                    .items_center()
                    .bg(rgb(WHITE))
                    .border_1()
                    .border_color(rgb(LINE))
                    .aria_label(text(locale, Message::NameBox))
                    .child(
                        Input::new(&self.name_box)
                            .small()
                            .appearance(false)
                            .w_full(),
                    ),
            )
            .child(edit_button(
                "cancel-edit",
                "✕",
                text(locale, Message::CancelEdit),
                editing,
                entity.clone(),
                false,
            ))
            .child(edit_button(
                "commit-edit",
                "✓",
                text(locale, Message::CommitEdit),
                editing,
                entity,
                true,
            ))
            .child(
                div()
                    .w(px(22.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(13.))
                    .text_color(rgb(0x7f6a00))
                    .child("fx"),
            )
            .child(
                div()
                    .flex_1()
                    .h(px(26.))
                    .px_2()
                    .flex()
                    .items_center()
                    .bg(rgb(WHITE))
                    .border_1()
                    .border_color(rgb(if editing { GREEN } else { LINE }))
                    .child(Input::new(&self.formula).small().appearance(false).w_full()),
            )
    }

    fn visible(&self) -> VisibleWindow {
        let (scroll_x, scroll_y, view_w, view_h) = self.sheet_scroll.origin();
        visible_window(scroll_x, scroll_y, view_w, view_h)
    }

    fn grid(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let visible = self.visible();
        let mut column = div()
            .flex()
            .flex_col()
            .flex_1()
            .w_full()
            .min_h(px(0.))
            .bg(rgb(WHITE));
        if self.show_headings {
            column = column.child(self.column_headings(&visible));
        }
        column.child(self.grid_body(&visible, cx))
    }

    fn column_headings(&self, visible: &VisibleWindow) -> impl IntoElement {
        let (selected_col, _) = self.selection();
        let mut labels = div().flex().flex_row().ml(px(-visible.col_slip));
        for col in visible.col_start..visible.col_start + visible.col_count {
            labels = labels.child(heading_box(
                CELL_WIDTH,
                CELL_HEIGHT,
                column_name(col),
                col == selected_col,
            ));
        }
        div()
            .h(px(CELL_HEIGHT))
            .flex()
            .flex_row()
            .child(heading_box(HEADING_WIDTH, CELL_HEIGHT, String::new(), false))
            .child(
                div()
                    .flex_1()
                    .h(px(CELL_HEIGHT))
                    .overflow_hidden()
                    .child(labels),
            )
    }

    fn row_headings(&self, visible: &VisibleWindow) -> impl IntoElement {
        let (_, selected_row) = self.selection();
        let mut labels = div().flex().flex_col().mt(px(-visible.row_slip));
        for row in visible.row_start..visible.row_start + visible.row_count {
            labels = labels.child(heading_box(
                HEADING_WIDTH,
                CELL_HEIGHT,
                (row + 1).to_string(),
                row == selected_row,
            ));
        }
        div()
            .w(px(HEADING_WIDTH))
            .overflow_hidden()
            .child(labels)
    }

    fn grid_body(&self, visible: &VisibleWindow, cx: &mut Context<Self>) -> impl IntoElement {
        let mut row = div().flex().flex_row().flex_1().w_full().min_h(px(0.));
        if self.show_headings {
            row = row.child(self.row_headings(visible));
        }
        row.child(
            div()
                .relative()
                .flex_1()
                .min_w(px(0.))
                .min_h(px(0.))
                .child(self.sheet_grid(visible, cx))
                .child(sheet_scrollbar(Scrollbar::vertical(&self.sheet_scroll)))
                .child(sheet_scrollbar(Scrollbar::horizontal(&self.sheet_scroll))),
        )
    }

    /// The cells live in this box. It is clipped to the viewport and shifted by
    /// the leftover pixels, so the wheel reveals one pixel at a time. The first
    /// child is exactly the viewport; its bounds place the scrollbars.
    fn sheet_grid(&self, visible: &VisibleWindow, cx: &mut Context<Self>) -> impl IntoElement {
        let scroll = self.sheet_scroll.clone();
        let measure = scroll.clone();
        let entity = cx.entity();
        div()
            .on_children_prepainted(move |bounds, window, _| {
                if let Some(viewport) = bounds.first().copied()
                    && measure.set_viewport(viewport)
                {
                    window.request_animation_frame();
                }
            })
            .id("sheet-grid")
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(rgb(WHITE))
            .on_scroll(move |event, window, cx| {
                // The delta lands immediately. One callback redraws the latest
                // position, so a trackpad burst does not rebuild the grid per event.
                if scroll.apply_wheel(event) && scroll.queue_frame() {
                    let scroll = scroll.clone();
                    let entity = entity.clone();
                    window.on_next_frame(move |_, cx| {
                        scroll.clear_frame();
                        entity.update(cx, |_, cx| cx.notify());
                    });
                }
                cx.stop_propagation();
            })
            .child(
                div().size_full().relative().overflow_hidden().child(
                    div()
                        .absolute()
                        .left(px(-visible.col_slip))
                        .top(px(-visible.row_slip))
                        .child(self.visible_cells(visible, cx)),
                ),
            )
    }

    fn visible_cells(&self, visible: &VisibleWindow, cx: &mut Context<Self>) -> impl IntoElement {
        let mut table = div().flex().flex_col();
        for row in visible.row_start..visible.row_start + visible.row_count {
            table = table.child(self.data_row(row, visible, cx));
        }
        table
    }

    fn data_row(&self, row: usize, visible: &VisibleWindow, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let (selected_col, selected_row) = self.selection();
        let sheet_index = self.active_sheet;
        let show_gridlines = self.show_gridlines;
        let edit_in_cell = self.editing && !self.show_formula_bar;
        let cut_here = self.cut_from;
        let cells = &self.sheets[sheet_index].cells;

        let mut line = div().flex().flex_row();
        for col in visible.col_start..visible.col_start + visible.col_count {
            let cell = cells.get(&(col, row)).cloned().unwrap_or_default();
            let selected = col == selected_col && row == selected_row;
            let cut = cut_here == Some((sheet_index, col, row));
            line = line.child(data_cell(
                sheet_index,
                col,
                row,
                cell,
                selected,
                cut,
                edit_in_cell && selected,
                show_gridlines,
                self.formula.clone(),
                entity.clone(),
            ));
        }
        line
    }

    fn sheet_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let locale = self.locale;
        let active = self.active_sheet;
        div()
            .h(px(32.))
            .flex()
            .items_center()
            .gap(px(4.))
            .px_2()
            .bg(rgb(CANVAS))
            .border_t_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .id("sheet-tabs")
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .overflow_x_scrollbar()
                    .children(self.sheets.iter().enumerate().map(|(index, sheet)| {
                        let selected = index == active;
                        let label = self.sheet_label(sheet.number);
                        let entity = entity.clone();
                        div()
                            .id(("sheet-tab", index))
                            .h(px(24.))
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .rounded_tl(px(4.))
                            .rounded_tr(px(4.))
                            .whitespace_nowrap()
                            .bg(rgb(if selected { WHITE } else { CANVAS }))
                            .text_color(rgb(if selected { GREEN } else { INK }))
                            .border_t_1()
                            .border_color(rgb(if selected { GREEN } else { CANVAS }))
                            .hover(|style| style.bg(rgb(if selected { WHITE } else { HOVER })))
                            .child(label)
                            .on_click(move |_, window, cx| {
                                entity.update(cx, |this, cx| {
                                    this.open_sheet(index, window, cx);
                                });
                                window.refresh();
                            })
                    })),
            )
            .child({
                let label = text(locale, Message::AddSheet);
                div()
                    .id("add-sheet")
                    .h(px(24.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .rounded(px(4.))
                    .aria_label(label)
                    .hover(|style| style.bg(rgb(HOVER)))
                    .child("+")
                    .child(label)
                    .on_click({
                        let entity = entity.clone();
                        move |_, window, cx| {
                            entity.update(cx, |this, cx| {
                                this.apply(CommandId::AddSheet, window, cx);
                            });
                            window.refresh();
                        }
                    })
            })
    }

    fn status_bar(&self, locale: Locale, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let notice = self.notice_text();
        let language = text(
            locale,
            match locale {
                Locale::English => Message::English,
                Locale::Spanish => Message::Spanish,
            },
        );
        div()
            .h(px(28.))
            .flex()
            .items_center()
            .justify_between()
            .px_3()
            .bg(rgb(CANVAS))
            .border_t_1()
            .border_color(rgb(LINE))
            .text_size(px(12.))
            .child(notice)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .id("status-language")
                            .px(px(8.))
                            .h(px(20.))
                            .flex()
                            .items_center()
                            .rounded(px(4.))
                            .hover(|style| style.bg(rgb(HOVER)))
                            .child(language)
                            .on_click(move |_, window, cx| {
                                entity.update(cx, |this, cx| {
                                    let next = match this.locale {
                                        Locale::English => Locale::Spanish,
                                        Locale::Spanish => Locale::English,
                                    };
                                    this.set_locale(next, window, cx);
                                    cx.notify();
                                });
                                window.refresh();
                            }),
                    )
                    .child("100%"),
            )
    }
}

fn backstage_item(
    id: &'static str,
    label: String,
    back: bool,
    entity: Entity<SpreadsheetApp>,
    command: CommandId,
    leaves: bool,
) -> impl IntoElement {
    let unavailable = !leaves && command == CommandId::Unavailable;
    let item = div()
        .id(id)
        .h(px(36.))
        .px(px(18.))
        .flex()
        .items_center()
        .text_size(px(14.))
        .text_color(rgb(if unavailable { DISABLED } else { WHITE }))
        .bg(rgb(if back { GREEN_DARK } else { GREEN }))
        .child(label);
    if unavailable {
        item
    } else {
        item.hover(|style| style.bg(rgb(GREEN_DARK))).on_click(move |_, window, cx| {
            entity.update(cx, |this, cx| {
                if leaves {
                    this.backstage = false;
                    this.notice = Notice::Ready;
                    cx.notify();
                } else {
                    this.apply(command, window, cx);
                }
            });
            window.refresh();
        })
    }
}

fn edit_button(
    id: &'static str,
    mark: &'static str,
    label: &'static str,
    enabled: bool,
    entity: Entity<SpreadsheetApp>,
    commit: bool,
) -> impl IntoElement {
    let mut button = div()
        .id(id)
        .w(px(24.))
        .h(px(24.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .text_size(px(13.))
        .text_color(rgb(if enabled { INK } else { DISABLED }))
        .aria_label(label)
        .child(mark);
    if enabled {
        button = button.hover(|style| style.bg(rgb(HOVER))).on_click(move |_, window, cx| {
            entity.update(cx, |this, cx| {
                if commit {
                    this.commit_edit(window, cx);
                } else {
                    this.cancel_edit(window, cx);
                }
                this.focus_grid = true;
                cx.notify();
            });
            window.refresh();
        });
    }
    button
}

fn sheet_scrollbar(bar: Scrollbar) -> impl IntoElement {
    bar.mode(ScrollbarMode::Always).styles(|styles| {
        styles
            .track(|track| track.bg(rgb(SCROLL_TRACK).into()).width(px(12.)))
            .thumb(|thumb| {
                thumb
                    .bg(rgb(SCROLL_THUMB))
                    .width(px(8.))
                    .radius(px(4.))
                    .min_length(px(28.))
            })
            .thumb_hover(|thumb| thumb.bg(rgb(SCROLL_THUMB_ACTIVE)))
            .thumb_active(|thumb| thumb.bg(rgb(INK)))
    })
}

fn heading_box(width: f32, height: f32, label: String, selected: bool) -> impl IntoElement {
    // A flex item shrinks by default. The header row is a few columns wider
    // than the viewport, so without this the letters get narrower than the
    // cells and the grid drifts out from under them.
    div()
        .w(px(width))
        .h(px(height))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(if selected { GREEN } else { CANVAS }))
        .text_color(rgb(if selected { WHITE } else { MUTED }))
        .border_r_1()
        .border_b_1()
        .border_color(rgb(GRID))
        .text_size(px(11.))
        .child(label)
}

fn data_cell(
    sheet: usize,
    col: usize,
    row: usize,
    cell: Cell,
    selected: bool,
    cut: bool,
    edit_in_cell: bool,
    gridlines: bool,
    formula: Entity<InputState>,
    entity: Entity<SpreadsheetApp>,
) -> impl IntoElement {
    let mut text = div()
        .overflow_hidden()
        .whitespace_nowrap()
        .child(cell.text.clone());
    if cell.underline && !cell.text.is_empty() {
        text = text.underline();
    }

    let mut view = div()
        .id(("cell", (sheet * SHEET_ROWS + row) * SHEET_COLUMNS + col))
        .relative()
        .w(px(CELL_WIDTH))
        .h(px(CELL_HEIGHT))
        .flex()
        .items_center()
        .overflow_hidden()
        .px(px(4.))
        .bg(rgb(if selected { SELECTED } else { WHITE }))
        .text_color(rgb(if cut { MUTED } else { INK }))
        .text_size(px(12.))
        .border_r_1()
        .border_b_1()
        .border_color(rgb(if gridlines { GRID } else { WHITE }));

    view = match cell.align {
        Align::Left => view.justify_start(),
        Align::Center => view.justify_center(),
        Align::Right => view.justify_end(),
    };
    if cell.bold {
        view = view.font_weight(FontWeight::BOLD);
    }
    if cell.italic {
        view = view.italic();
    }

    if edit_in_cell {
        view = view.child(
            Input::new(&formula)
                .small()
                .appearance(false)
                .w_full(),
        );
    } else {
        view = view.child(text);
    }

    if selected || cut {
        let color = if cut { CUT } else { GREEN };
        let mut ring = div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .border_1()
            .border_color(rgb(color));
        if cut {
            ring = ring.border_dashed();
        }
        view = view.child(ring);
    }

    view.on_click(move |_, window, cx| {
        entity.update(cx, |this, cx| {
            this.select(col, row, window, cx);
        });
        window.refresh();
    })
}

fn label_id(message: Message) -> &'static str {
    match message {
        Message::Home => "tab-home",
        Message::Insert => "tab-insert",
        Message::PageLayout => "tab-page-layout",
        Message::Formulas => "tab-formulas",
        Message::Data => "tab-data",
        Message::Review => "tab-review",
        Message::View => "tab-view",
        _ => "tab",
    }
}

fn main() {
    application().with_assets(assets::Assets).run(|cx| {
        init(cx);

        open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1280.), px(840.)),
                    cx,
                ))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Cifra".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            cx,
            |window, cx| cx.new(|cx| SpreadsheetApp::new(window, cx)),
        )
        .detach_and_log_err(cx);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_box_addresses_parse() {
        assert_eq!(parse_cell_address("A1"), Some((0, 0)));
        assert_eq!(parse_cell_address(" c5 "), Some((2, 4)));
        assert_eq!(parse_cell_address("AA10"), Some((26, 9)));
        assert_eq!(parse_cell_address("XFD1048576"), Some((SHEET_COLUMNS - 1, SHEET_ROWS - 1)));
        assert_eq!(parse_cell_address("A0"), None);
        assert_eq!(parse_cell_address("XFE1"), None);
        assert_eq!(parse_cell_address("1A"), None);
        assert_eq!(parse_cell_address(""), None);
    }

    #[test]
    fn column_names_match_excel() {
        assert_eq!(column_name(0), "A");
        assert_eq!(column_name(25), "Z");
        assert_eq!(column_name(26), "AA");
        assert_eq!(column_name(SHEET_COLUMNS - 1), "XFD");
        assert_eq!(cell_address(0, 0), "A1");
        assert_eq!(cell_address(26, 9), "AA10");
        assert_eq!(cell_address(SHEET_COLUMNS - 1, SHEET_ROWS - 1), "XFD1048576");
    }

    #[test]
    fn scrolling_reveals_later_cells() {
        let origin = visible_window(0., 0., CELL_WIDTH as f64 * 10., CELL_HEIGHT as f64 * 20.);
        assert_eq!(origin.col_start, 0);
        assert_eq!(origin.row_start, 0);
        assert_eq!(origin.col_slip, 0.);
        assert_eq!(origin.row_slip, 0.);

        let shifted = visible_window(
            (CELL_WIDTH + 12.) as f64,
            (CELL_HEIGHT * 3. + 4.) as f64,
            800.,
            400.,
        );
        assert_eq!(shifted.col_start, 1);
        assert_eq!(shifted.row_start, 3);
        assert_eq!(shifted.col_slip, 12.);
        assert_eq!(shifted.row_slip, 4.);
        assert!(shifted.col_start + shifted.col_count < SHEET_COLUMNS);
        assert!(shifted.row_start + shifted.row_count < SHEET_ROWS);
    }

    #[test]
    fn scrolling_moves_one_pixel_at_a_time() {
        let view_w = CELL_WIDTH as f64 * 8.;
        let view_h = CELL_HEIGHT as f64 * 10.;
        let mut previous = visible_window(0., 0., view_w, view_h);
        for step in 1..80 {
            let next = visible_window(step as f64, step as f64, view_w, view_h);
            assert!(next.col_start - previous.col_start <= 1);
            assert!(next.row_start - previous.row_start <= 1);
            if next.row_start == previous.row_start {
                assert!((next.row_slip - previous.row_slip - 1.).abs() < 0.01);
            } else {
                assert_eq!(next.row_slip, 0.);
                assert_eq!(previous.row_slip, CELL_HEIGHT - 1.);
            }
            previous = next;
        }
        assert_eq!(previous.row_start, 3);
        assert_eq!(previous.row_slip, 13.);
        assert_eq!(previous.col_start, 0);
        assert_eq!(previous.col_slip, 79.);
    }

    #[test]
    fn scrolling_stops_at_the_last_cell() {
        let view_w = CELL_WIDTH as f64 * 4.;
        let view_h = CELL_HEIGHT as f64 * 4.;
        let max_x = SHEET_COLUMNS as f64 * CELL_WIDTH as f64 - view_w;
        let max_y = SHEET_ROWS as f64 * CELL_HEIGHT as f64 - view_h;
        let almost = visible_window(max_x - 1., max_y - 1., view_w, view_h);
        let end = visible_window(f64::MAX, f64::MAX, view_w, view_h);
        assert_eq!(almost.col_start, SHEET_COLUMNS - 5);
        assert_eq!(almost.row_start, SHEET_ROWS - 5);
        assert_eq!(almost.col_slip, CELL_WIDTH - 1.);
        assert_eq!(almost.row_slip, CELL_HEIGHT - 1.);
        assert_eq!(end.col_start, SHEET_COLUMNS - 4);
        assert_eq!(end.row_start, SHEET_ROWS - 4);
        assert_eq!(end.col_slip, 0.);
        assert_eq!(end.row_slip, 0.);
        assert_eq!(end.col_start + end.col_count, SHEET_COLUMNS);
        assert_eq!(end.row_start + end.row_count, SHEET_ROWS);
        assert_eq!(end.col_start, almost.col_start + 1);
        assert_eq!(end.row_start, almost.row_start + 1);
    }

    #[test]
    fn scrollbar_tracks_the_measured_grid() {
        let scroll = SheetScroll::new();
        assert_eq!(scroll.viewport_bounds().size.width, px(0.));
        assert_eq!(scroll.viewport_bounds().size.height, px(0.));
        let grid = Bounds {
            origin: point(px(48.), px(160.)),
            size: size(px(900.), px(500.)),
        };
        assert!(scroll.set_viewport(grid));
        assert_eq!(scroll.viewport_bounds(), grid);
        assert!(!scroll.set_viewport(grid));
    }

    #[test]
    fn scrollbar_thumb_follows_the_displacement() {
        let viewport = CELL_HEIGHT as f64 * 20.;
        let top = scroll_extent(0., viewport, CELL_HEIGHT as f64, SHEET_ROWS);
        let lower = scroll_extent(
            400. * CELL_HEIGHT as f64,
            viewport,
            CELL_HEIGHT as f64,
            SHEET_ROWS,
        );
        assert!(lower > top);
        assert!((top / viewport - SCROLL_MIN_PAGES).abs() < 0.01);
        assert_eq!(scroll_extent(0., viewport, CELL_HEIGHT as f64, SHEET_ROWS), top);
        let end_y = SHEET_ROWS as f64 * CELL_HEIGHT as f64 - viewport;
        assert_eq!(
            scroll_extent(end_y, viewport, CELL_HEIGHT as f64, SHEET_ROWS),
            SHEET_ROWS as f64 * CELL_HEIGHT as f64
        );

        let view_w = CELL_WIDTH as f64 * 10.;
        let left = scroll_extent(0., view_w, CELL_WIDTH as f64, SHEET_COLUMNS);
        let right = scroll_extent(
            200. * CELL_WIDTH as f64,
            view_w,
            CELL_WIDTH as f64,
            SHEET_COLUMNS,
        );
        assert!(right > left);
        assert!((left / view_w - SCROLL_MIN_PAGES).abs() < 0.01);
        let end_x = SHEET_COLUMNS as f64 * CELL_WIDTH as f64 - view_w;
        assert_eq!(
            scroll_extent(end_x, view_w, CELL_WIDTH as f64, SHEET_COLUMNS),
            SHEET_COLUMNS as f64 * CELL_WIDTH as f64
        );

        let scroll = SheetScroll::new();
        let top_size = scroll.content_size();
        assert!(scroll.scroll_by(0., 400. * CELL_HEIGHT as f64));
        let lower_size = scroll.content_size();
        assert!(lower_size.height > top_size.height);
        assert_eq!(lower_size.width, top_size.width);

        scroll.start_drag();
        let frozen = scroll.content_size();
        let extent = f64::from(frozen.height.as_f32());
        let (_, _, _, view_h) = scroll.origin();
        scroll.set_offset(point(px(0.), px(-(extent - view_h) as f32)));
        let (_, y, _, _) = scroll.origin();
        assert!((y - (extent - view_h)).abs() < 1.);
        let sheet_max = SHEET_ROWS as f64 * CELL_HEIGHT as f64 - view_h;
        assert!(y < sheet_max - CELL_HEIGHT as f64);
        assert_eq!(scroll.content_size(), frozen);
        scroll.end_drag();
        assert!(scroll.content_size().height > frozen.height);

        let (x, y, _, _) = scroll.origin();
        assert!(scroll.scroll_by(-x, -y));
        assert_eq!(scroll.content_size().height, top_size.height);
        assert_eq!(scroll.content_size().width, top_size.width);
    }

    #[test]
    fn owned_scroll_stops_on_the_last_pixel() {
        let scroll = SheetScroll::new();
        let (_, _, view_w, view_h) = scroll.origin();
        let max_x = SHEET_COLUMNS as f64 * CELL_WIDTH as f64 - view_w;
        let max_y = SHEET_ROWS as f64 * CELL_HEIGHT as f64 - view_h;
        assert!(scroll.scroll_by(max_x + 40., max_y + 40.));
        let (x, y, _, _) = scroll.origin();
        assert_eq!(x, max_x);
        assert_eq!(y, max_y);
        assert!(!scroll.scroll_by(1., 1.));
        assert!(scroll.scroll_by(-22., -CELL_HEIGHT as f64));
        let (x, y, _, _) = scroll.origin();
        assert_eq!(x, max_x - 22.);
        assert_eq!(y, max_y - CELL_HEIGHT as f64);
    }

    #[test]
    fn each_sheet_keeps_its_own_scroll() {
        let mut sheets = vec![Sheet::new(1), Sheet::new(2)];
        sheets[0].selected_col = 4;
        sheets[0].selected_row = 40;
        sheets[1].selected_col = 1;
        sheets[1].selected_row = 2;
        let mut active = 0;
        let scroll = SheetScroll::new();
        assert!(scroll.scroll_by(3. * CELL_WIDTH as f64, 40. * CELL_HEIGHT as f64));

        assert!(activate_sheet(&mut sheets, &mut active, 1, &scroll));
        let (x, y, _, _) = scroll.origin();
        assert_eq!(x, 0.);
        assert_eq!(y, 0.);
        assert_eq!(active, 1);
        assert!(scroll.scroll_by(CELL_WIDTH as f64, 2. * CELL_HEIGHT as f64));

        assert!(activate_sheet(&mut sheets, &mut active, 0, &scroll));
        let (x, y, _, _) = scroll.origin();
        assert_eq!(x, 3. * CELL_WIDTH as f64);
        assert_eq!(y, 40. * CELL_HEIGHT as f64);
        assert_eq!(sheets[0].selected_col, 4);
        assert_eq!(sheets[0].selected_row, 40);

        assert!(activate_sheet(&mut sheets, &mut active, 1, &scroll));
        let (x, y, _, _) = scroll.origin();
        assert_eq!(x, CELL_WIDTH as f64);
        assert_eq!(y, 2. * CELL_HEIGHT as f64);
        assert_eq!(sheets[1].selected_col, 1);
        assert_eq!(sheets[1].selected_row, 2);
        assert!(!activate_sheet(&mut sheets, &mut active, 1, &scroll));
    }

    #[test]
    fn wheel_frames_collapse_until_the_next_draw() {
        let scroll = SheetScroll::new();
        assert!(scroll.scroll_by(0., 12.));
        assert!(scroll.queue_frame());
        assert!(!scroll.queue_frame());
        scroll.clear_frame();
        assert!(scroll.queue_frame());
    }

    #[test]
    fn blank_cell_keeps_formatting() {
        assert!(Cell::default().is_blank());
        let mut cell = Cell::default();
        cell.bold = true;
        assert!(!cell.is_blank());
        cell.bold = false;
        cell.align = Align::Right;
        assert!(!cell.is_blank());
    }
}
