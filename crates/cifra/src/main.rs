//! Cifra workbook surface: ribbon, formula bar, grid, and sheet tabs.
//! Cell text is stored and shown as typed. Nothing here evaluates a formula.

mod i18n;
mod workbook;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::component::Sizable;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::{ScrollableElement, Scrollbar, ScrollbarHandle, ScrollbarMode};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, ClipboardItem, CursorStyle, Entity, FocusHandle, Focusable, FontWeight,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, PathPromptOptions, Pixels, Point,
    ScrollDelta, ScrollEvent, Size, Subscription, TitlebarOptions, Window, WindowBounds,
    WindowOptions, application, assets, div, init, open_window, point, px, rgb, size,
};
use i18n::{Message, text};
use shell::theme::{
    ACTIVE, CANVAS, CUT, DISABLED, GREEN, GREEN_DARK, GRID, HOVER, INK, LINE, MUTED, RANGE,
    SCROLL_THUMB, SCROLL_THUMB_ACTIVE, SCROLL_TRACK, SELECTED, WHITE,
};
use shell::{Locale, initial_locale};

/// One worksheet, same limits as Excel: column XFD and row 1048576.
/// Only the rows and columns inside the viewport are built.
const SHEET_COLUMNS: usize = 16_384;
const SHEET_ROWS: usize = 1_048_576;
const CELL_WIDTH: f32 = 96.;
const CELL_HEIGHT: f32 = 22.;
const HEADING_WIDTH: f32 = 46.;
const MIN_COL_WIDTH: f32 = 24.;
const MAX_COL_WIDTH: f32 = 800.;
const MIN_ROW_HEIGHT: f32 = 16.;
const MAX_ROW_HEIGHT: f32 = 400.;
const RESIZE_GRIP: f32 = 6.;
const FILL_HANDLE: f32 = 7.;
const OVERSCAN: usize = 2;
/// Extra viewports kept past the current page. The thumb shrinks as this runway grows.
const SCROLL_RUNWAY: f64 = 3.;
/// Viewports the scrollbar represents at the origin, so the thumb starts at about a quarter.
const SCROLL_MIN_PAGES: f64 = 4.;
const ZOOM_MIN: u16 = 25;
const ZOOM_MAX: u16 = 400;
const ZOOM_STEP: u16 = 10;
const ZOOM_PRESETS: &[u16] = &[50, 75, 100, 125, 150, 200, 400];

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

#[derive(Clone)]
struct Sheet {
    id: usize,
    number: usize,
    /// Custom tab name. Empty means the localized default, `Sheet 1` / `Hoja 1`.
    name: String,
    cells: HashMap<(usize, usize), Cell>,
    selected_col: usize,
    selected_row: usize,
    /// Opposite corner of the selection. Equal to the active cell for a single cell.
    anchor_col: usize,
    anchor_row: usize,
    /// Scroll of this sheet, in pixels. The window keeps one viewport and swaps
    /// these values when the user changes sheets.
    scroll_x: f64,
    scroll_y: f64,
    /// Custom column widths in unzoomed pixels. Missing entries use `CELL_WIDTH`.
    col_widths: HashMap<usize, f32>,
    /// Custom row heights in unzoomed pixels. Missing entries use `CELL_HEIGHT`.
    row_heights: HashMap<usize, f32>,
}

impl Sheet {
    fn new(id: usize, number: usize) -> Self {
        Self {
            id,
            number,
            name: String::new(),
            cells: HashMap::new(),
            selected_col: 0,
            selected_row: 0,
            anchor_col: 0,
            anchor_row: 0,
            scroll_x: 0.,
            scroll_y: 0.,
            col_widths: HashMap::new(),
            row_heights: HashMap::new(),
        }
    }

    fn col_width(&self, col: usize) -> f32 {
        self.col_widths.get(&col).copied().unwrap_or(CELL_WIDTH)
    }

    fn row_height(&self, row: usize) -> f32 {
        self.row_heights.get(&row).copied().unwrap_or(CELL_HEIGHT)
    }

    fn set_col_width(&mut self, col: usize, width: f32) {
        let width = width.clamp(MIN_COL_WIDTH, MAX_COL_WIDTH);
        if (width - CELL_WIDTH).abs() < 0.05 {
            self.col_widths.remove(&col);
        } else {
            self.col_widths.insert(col, width);
        }
    }

    fn set_row_height(&mut self, row: usize, height: f32) {
        let height = height.clamp(MIN_ROW_HEIGHT, MAX_ROW_HEIGHT);
        if (height - CELL_HEIGHT).abs() < 0.05 {
            self.row_heights.remove(&row);
        } else {
            self.row_heights.insert(row, height);
        }
    }

    fn col_axis(&self) -> SizeAxis {
        SizeAxis::from_overrides(CELL_WIDTH, self.col_widths.clone())
    }

    fn row_axis(&self) -> SizeAxis {
        SizeAxis::from_overrides(CELL_HEIGHT, self.row_heights.clone())
    }

    fn has_content(&self) -> bool {
        self.cells.values().any(|cell| !cell.is_blank())
    }

    fn range(&self) -> CellRange {
        CellRange::new(
            self.anchor_col,
            self.anchor_row,
            self.selected_col,
            self.selected_row,
        )
    }
}

/// Inclusive rectangle of cells. `anchor` is where the selection started and
/// `active` is the cell the formula bar edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CellRange {
    min_col: usize,
    min_row: usize,
    max_col: usize,
    max_row: usize,
}

impl CellRange {
    fn new(anchor_col: usize, anchor_row: usize, active_col: usize, active_row: usize) -> Self {
        Self {
            min_col: anchor_col.min(active_col),
            min_row: anchor_row.min(active_row),
            max_col: anchor_col.max(active_col),
            max_row: anchor_row.max(active_row),
        }
    }

    fn contains(self, col: usize, row: usize) -> bool {
        col >= self.min_col && col <= self.max_col && row >= self.min_row && row <= self.max_row
    }

    fn is_single(self) -> bool {
        self.min_col == self.max_col && self.min_row == self.max_row
    }

    fn label(self, active_col: usize, active_row: usize) -> String {
        if self.is_single() {
            cell_address(active_col, active_row)
        } else {
            format!(
                "{}:{}",
                cell_address(self.min_col, self.min_row),
                cell_address(self.max_col, self.max_row)
            )
        }
    }

    fn width(self) -> usize {
        self.max_col - self.min_col + 1
    }

    fn height(self) -> usize {
        self.max_row - self.min_row + 1
    }

    fn union_point(self, col: usize, row: usize) -> Self {
        Self {
            min_col: self.min_col.min(col),
            min_row: self.min_row.min(row),
            max_col: self.max_col.max(col),
            max_row: self.max_row.max(row),
        }
    }
}

/// Column widths or row heights. Unset indexes keep `default_size`.
#[derive(Clone, Debug)]
struct SizeAxis {
    default_size: f32,
    overrides: HashMap<usize, f32>,
}

impl SizeAxis {
    fn new(default_size: f32) -> Self {
        Self {
            default_size,
            overrides: HashMap::new(),
        }
    }

    fn from_overrides(default_size: f32, overrides: HashMap<usize, f32>) -> Self {
        Self {
            default_size,
            overrides,
        }
    }

    fn scaled(&self, factor: f32) -> Self {
        Self {
            default_size: self.default_size * factor,
            overrides: self
                .overrides
                .iter()
                .map(|(&index, &size)| (index, size * factor))
                .collect(),
        }
    }

    fn size(&self, index: usize) -> f32 {
        self.overrides
            .get(&index)
            .copied()
            .unwrap_or(self.default_size)
    }

    fn offset(&self, index: usize) -> f64 {
        let mut extra = 0.;
        if !self.overrides.is_empty() {
            for (&at, &size) in &self.overrides {
                if at < index {
                    extra += (size - self.default_size) as f64;
                }
            }
        }
        index as f64 * self.default_size as f64 + extra
    }

    fn content_px(&self, limit: usize) -> f64 {
        self.offset(limit)
    }

    fn index_at(&self, scroll: f64, limit: usize) -> (usize, f32) {
        if limit == 0 {
            return (0, 0.);
        }
        let scroll = scroll.max(0.);
        if self.overrides.is_empty() {
            let start = ((scroll / self.default_size as f64).floor() as usize).min(limit - 1);
            let slip = (scroll - start as f64 * self.default_size as f64) as f32;
            return (start, slip.max(0.));
        }
        let mut lo = 0usize;
        let mut hi = limit - 1;
        while lo < hi {
            let mid = (lo + hi + 1) / 2;
            if self.offset(mid) <= scroll {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        let slip = (scroll - self.offset(lo)) as f32;
        (lo, slip.max(0.))
    }
}

fn clamp_zoom(zoom: u16) -> u16 {
    zoom.clamp(ZOOM_MIN, ZOOM_MAX)
}

fn zoom_scale(zoom: u16) -> f32 {
    clamp_zoom(zoom) as f32 / 100.
}

/// Copy `source` into `dest` by repeating the source block. Cells that stay
/// inside `source` are left alone. Source values come from `cells`, which is
/// captured before the fill writes anything.
fn fill_copies(
    source: CellRange,
    dest: CellRange,
    cells: &HashMap<(usize, usize), Cell>,
) -> Vec<((usize, usize), Cell)> {
    let width = source.width() as isize;
    let height = source.height() as isize;
    let mut writes = Vec::new();
    for row in dest.min_row..=dest.max_row {
        for col in dest.min_col..=dest.max_col {
            if source.contains(col, row) {
                continue;
            }
            let src_col = source.min_col
                + (col as isize - source.min_col as isize).rem_euclid(width) as usize;
            let src_row = source.min_row
                + (row as isize - source.min_row as isize).rem_euclid(height) as usize;
            let cell = cells.get(&(src_col, src_row)).cloned().unwrap_or_default();
            writes.push(((col, row), cell));
        }
    }
    writes
}

#[derive(Clone)]
struct ClipboardBlock {
    rows: Vec<Vec<Cell>>,
    cut: Option<CutMark>,
    /// Tab-separated text last written to the system clipboard for this block.
    tsv: String,
}

#[derive(Clone, Copy)]
struct CutMark {
    sheet_id: usize,
    range: CellRange,
}

#[derive(Clone)]
struct HistoryEntry {
    sheets: Vec<Sheet>,
    active_sheet: usize,
    next_sheet_number: usize,
    next_sheet_id: usize,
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
#[cfg(test)]
fn activate_sheet(
    sheets: &mut [Sheet],
    active: &mut usize,
    index: usize,
    scroll: &SheetScroll,
) -> bool {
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
    Undo,
    Redo,
    Zoom,
    NewWorkbook,
    OpenWorkbook,
    SaveWorkbook,
    SaveWorkbookAs,
    CloseWorkbook,
    Unavailable,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Notice {
    Ready,
    Unavailable,
    Saved,
    Opened,
    OpenFailed,
    SaveFailed,
    DialogFailed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PendingFile {
    Open,
    New,
    Close,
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
            Item {
                id: "undo",
                label: Message::Undo,
                command: CommandId::Undo,
            },
            Item {
                id: "redo",
                label: Message::Redo,
                command: CommandId::Redo,
            },
            Item {
                id: "paste",
                label: Message::Paste,
                command: CommandId::Paste,
            },
            Item {
                id: "cut",
                label: Message::Cut,
                command: CommandId::Cut,
            },
            Item {
                id: "copy",
                label: Message::Copy,
                command: CommandId::Copy,
            },
        ],
    },
    Group {
        title: Message::Font,
        items: &[
            Item {
                id: "bold",
                label: Message::Bold,
                command: CommandId::ToggleBold,
            },
            Item {
                id: "italic",
                label: Message::Italic,
                command: CommandId::ToggleItalic,
            },
            Item {
                id: "underline",
                label: Message::Underline,
                command: CommandId::ToggleUnderline,
            },
        ],
    },
    Group {
        title: Message::Alignment,
        items: &[
            Item {
                id: "align-left",
                label: Message::AlignLeft,
                command: CommandId::Align(Align::Left),
            },
            Item {
                id: "align-center",
                label: Message::Center,
                command: CommandId::Align(Align::Center),
            },
            Item {
                id: "align-right",
                label: Message::AlignRight,
                command: CommandId::Align(Align::Right),
            },
        ],
    },
    Group {
        title: Message::Number,
        items: &[
            Item {
                id: "general",
                label: Message::General,
                command: CommandId::Unavailable,
            },
            Item {
                id: "percent",
                label: Message::Percent,
                command: CommandId::Unavailable,
            },
            Item {
                id: "currency",
                label: Message::Currency,
                command: CommandId::Unavailable,
            },
        ],
    },
];

const INSERT: &[Group] = &[
    Group {
        title: Message::Tables,
        items: &[Item {
            id: "tables",
            label: Message::Tables,
            command: CommandId::Unavailable,
        }],
    },
    Group {
        title: Message::Illustrations,
        items: &[
            Item {
                id: "pictures",
                label: Message::Pictures,
                command: CommandId::Unavailable,
            },
            Item {
                id: "shapes",
                label: Message::Shapes,
                command: CommandId::Unavailable,
            },
            Item {
                id: "charts",
                label: Message::Charts,
                command: CommandId::Unavailable,
            },
        ],
    },
];

const PAGE_LAYOUT: &[Group] = &[
    Group {
        title: Message::Themes,
        items: &[Item {
            id: "themes",
            label: Message::Themes,
            command: CommandId::Unavailable,
        }],
    },
    Group {
        title: Message::PageSetup,
        items: &[
            Item {
                id: "margins",
                label: Message::Margins,
                command: CommandId::Unavailable,
            },
            Item {
                id: "orientation",
                label: Message::Orientation,
                command: CommandId::Unavailable,
            },
            Item {
                id: "size",
                label: Message::Size,
                command: CommandId::Unavailable,
            },
        ],
    },
];

const FORMULAS: &[Group] = &[Group {
    title: Message::FunctionLibrary,
    items: &[
        Item {
            id: "insert-function",
            label: Message::InsertFunction,
            command: CommandId::Unavailable,
        },
        Item {
            id: "autosum",
            label: Message::AutoSum,
            command: CommandId::Unavailable,
        },
        Item {
            id: "recently-used",
            label: Message::RecentlyUsed,
            command: CommandId::Unavailable,
        },
    ],
}];

const DATA: &[Group] = &[
    Group {
        title: Message::SortAndFilter,
        items: &[
            Item {
                id: "sort",
                label: Message::Sort,
                command: CommandId::Unavailable,
            },
            Item {
                id: "filter",
                label: Message::Filter,
                command: CommandId::Unavailable,
            },
        ],
    },
    Group {
        title: Message::DataTools,
        items: &[Item {
            id: "text-to-columns",
            label: Message::TextToColumns,
            command: CommandId::Unavailable,
        }],
    },
];

const REVIEW: &[Group] = &[
    Group {
        title: Message::Proofing,
        items: &[Item {
            id: "spelling",
            label: Message::Spelling,
            command: CommandId::Unavailable,
        }],
    },
    Group {
        title: Message::Comments,
        items: &[Item {
            id: "new-comment",
            label: Message::NewComment,
            command: CommandId::Unavailable,
        }],
    },
];

const VIEW: &[Group] = &[
    Group {
        title: Message::WorkbookViews,
        items: &[
            Item {
                id: "normal",
                label: Message::Normal,
                command: CommandId::Unavailable,
            },
            Item {
                id: "page-break",
                label: Message::PageBreakPreview,
                command: CommandId::Unavailable,
            },
            Item {
                id: "page-layout-view",
                label: Message::PageLayoutView,
                command: CommandId::Unavailable,
            },
        ],
    },
    Group {
        title: Message::Show,
        items: &[
            Item {
                id: "formula-bar",
                label: Message::FormulaBar,
                command: CommandId::ToggleFormulaBar,
            },
            Item {
                id: "gridlines",
                label: Message::Gridlines,
                command: CommandId::ToggleGridlines,
            },
            Item {
                id: "headings",
                label: Message::Headings,
                command: CommandId::ToggleHeadings,
            },
        ],
    },
    Group {
        title: Message::Zoom,
        items: &[Item {
            id: "zoom",
            label: Message::Zoom,
            command: CommandId::Zoom,
        }],
    },
    Group {
        title: Message::Language,
        items: &[
            Item {
                id: "locale-en",
                label: Message::English,
                command: CommandId::SetLocale(Locale::English),
            },
            Item {
                id: "locale-es",
                label: Message::Spanish,
                command: CommandId::SetLocale(Locale::Spanish),
            },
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

/// Largest scroll that still keeps the last cell inside the viewport.
fn clamp_scroll(scroll: f64, content: f64, viewport: f64) -> f64 {
    scroll.clamp(0., (content - viewport).max(0.))
}

fn default_cols() -> SizeAxis {
    SizeAxis::new(CELL_WIDTH)
}

fn default_rows() -> SizeAxis {
    SizeAxis::new(CELL_HEIGHT)
}

/// Scrollbar range for one axis, in pixels.
///
/// On a blank sheet Excel does not map the thumb onto all 1,048,576 rows. The
/// range is the current position plus a few screens, and it shrinks again when
/// the user scrolls back. The wheel can still walk to the real sheet limit one
/// pixel at a time; only the thumb uses this range. At that limit the range is
/// the whole axis.
fn scroll_extent(position: f64, viewport: f64, axis: &SizeAxis, limit: usize) -> f64 {
    let cell = axis.default_size as f64;
    let page = (viewport / cell.max(1.)).ceil().max(1.);
    let (index, _) = axis.index_at(position, limit);
    let cells = (index as f64 + page * (1. + SCROLL_RUNWAY))
        .max(page * SCROLL_MIN_PAGES)
        .min(limit as f64)
        .max(index as f64 + page)
        .min(limit as f64);
    axis.offset(cells.ceil() as usize)
        .min(axis.content_px(limit))
}

/// One axis of the visible window. `scroll` grows as the user moves toward
/// later cells. The result slides by a fraction of a cell, then drops the cell
/// that left and builds the next one.
fn visible_span(scroll: f64, viewport: f64, axis: &SizeAxis, limit: usize) -> (usize, usize, f32) {
    let scroll = clamp_scroll(scroll, axis.content_px(limit), viewport);
    let (start, slip) = axis.index_at(scroll, limit);
    let mut covered = -(slip as f64);
    let mut count = 0usize;
    while start + count < limit && covered < viewport {
        covered += axis.size(start + count) as f64;
        count += 1;
    }
    count = (count + OVERSCAN).max(1).min(limit - start);
    (start, count, slip)
}

/// `scroll_x` and `scroll_y` are how far the sheet has moved, in pixels, growing
/// as the user scrolls right and down. `view_w` and `view_h` are the viewport.
fn visible_window(
    scroll_x: f64,
    scroll_y: f64,
    view_w: f64,
    view_h: f64,
    cols: &SizeAxis,
    rows: &SizeAxis,
) -> VisibleWindow {
    let (col_start, col_count, col_slip) = visible_span(scroll_x, view_w, cols, SHEET_COLUMNS);
    let (row_start, row_count, row_slip) = visible_span(scroll_y, view_h, rows, SHEET_ROWS);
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
    cols: SizeAxis,
    rows: SizeAxis,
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
            cols: default_cols(),
            rows: default_rows(),
        })))
    }

    fn axes(&self) -> (SizeAxis, SizeAxis) {
        let state = self.0.borrow();
        (state.cols.clone(), state.rows.clone())
    }

    fn set_axes(&self, cols: SizeAxis, rows: SizeAxis) {
        let mut state = self.0.borrow_mut();
        state.cols = cols;
        state.rows = rows;
        state.x = clamp_scroll(state.x, state.cols.content_px(SHEET_COLUMNS), state.view_w);
        state.y = clamp_scroll(state.y, state.rows.content_px(SHEET_ROWS), state.view_h);
    }

    fn scale_scroll(&self, factor: f64) {
        if (factor - 1.).abs() < f64::EPSILON {
            return;
        }
        let mut state = self.0.borrow_mut();
        state.x *= factor;
        state.y *= factor;
        state.frozen_x = None;
        state.frozen_y = None;
        state.x = clamp_scroll(state.x, state.cols.content_px(SHEET_COLUMNS), state.view_w);
        state.y = clamp_scroll(state.y, state.rows.content_px(SHEET_ROWS), state.view_h);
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

    /// Cell under a window point. Points outside the grid clamp to the nearest edge
    /// so a drag can keep extending the selection.
    fn cell_at(&self, position: Point<Pixels>, clamp: bool) -> Option<(usize, usize)> {
        let state = self.0.borrow();
        if !state.placed {
            return None;
        }
        let mut x = position.x.as_f32() - state.origin_x;
        let mut y = position.y.as_f32() - state.origin_y;
        if !clamp && (x < 0. || y < 0. || x >= state.view_w as f32 || y >= state.view_h as f32) {
            return None;
        }
        x = x.clamp(0., (state.view_w as f32 - 1.).max(0.));
        y = y.clamp(0., (state.view_h as f32 - 1.).max(0.));
        let (col, _) = state.cols.index_at(state.x + f64::from(x), SHEET_COLUMNS);
        let (row, _) = state.rows.index_at(state.y + f64::from(y), SHEET_ROWS);
        Some((col, row))
    }

    /// `dx` and `dy` are positive when the sheet moves toward later columns and rows.
    fn scroll_by(&self, dx: f64, dy: f64) -> bool {
        if dx == 0. && dy == 0. {
            return false;
        }
        let mut state = self.0.borrow_mut();
        let x = clamp_scroll(
            state.x + dx,
            state.cols.content_px(SHEET_COLUMNS),
            state.view_w,
        );
        let y = clamp_scroll(
            state.y + dy,
            state.rows.content_px(SHEET_ROWS),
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
        if view_w < 8. || view_h < 8. {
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
        state.x = clamp_scroll(state.x, state.cols.content_px(SHEET_COLUMNS), view_w);
        state.y = clamp_scroll(state.y, state.rows.content_px(SHEET_ROWS), view_h);
        true
    }

    fn apply_wheel(&self, event: &ScrollEvent) -> bool {
        let (dx, dy) = match event.delta {
            // Scrolling toward later cells is reported as a negative delta.
            ScrollDelta::Pixels(delta) => (delta.x.as_f32() as f64, delta.y.as_f32() as f64),
            ScrollDelta::Lines(delta) => {
                let (col, row) = {
                    let state = self.0.borrow();
                    (state.cols.default_size, state.rows.default_size)
                };
                (
                    f64::from(delta.x) * col as f64,
                    f64::from(delta.y) * row as f64,
                )
            }
        };
        self.scroll_by(-dx, -dy)
    }

    fn set_position(&self, x: f64, y: f64) {
        let mut state = self.0.borrow_mut();
        state.x = clamp_scroll(x, state.cols.content_px(SHEET_COLUMNS), state.view_w);
        state.y = clamp_scroll(y, state.rows.content_px(SHEET_ROWS), state.view_h);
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
                scroll_extent(state.x, state.view_w, &state.cols, SHEET_COLUMNS)
            });
            state.x = clamp_scroll(
                -f64::from(offset.x.as_f32()),
                extent.min(state.cols.content_px(SHEET_COLUMNS)),
                state.view_w,
            );
        }
        if offset.y != current.y {
            let extent = state
                .frozen_y
                .unwrap_or_else(|| scroll_extent(state.y, state.view_h, &state.rows, SHEET_ROWS));
            state.y = clamp_scroll(
                -f64::from(offset.y.as_f32()),
                extent.min(state.rows.content_px(SHEET_ROWS)),
                state.view_h,
            );
        }
    }

    fn content_size(&self) -> Size<Pixels> {
        let state = self.0.borrow();
        let width = state
            .frozen_x
            .unwrap_or_else(|| scroll_extent(state.x, state.view_w, &state.cols, SHEET_COLUMNS));
        let height = state
            .frozen_y
            .unwrap_or_else(|| scroll_extent(state.y, state.view_h, &state.rows, SHEET_ROWS));
        size(px(width as f32), px(height as f32))
    }

    fn start_drag(&self) {
        let mut state = self.0.borrow_mut();
        let frozen_x = scroll_extent(state.x, state.view_w, &state.cols, SHEET_COLUMNS);
        let frozen_y = scroll_extent(state.y, state.view_h, &state.rows, SHEET_ROWS);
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

/// `A1` or `A1:C3`. The active cell is the second address when a range is given.
fn parse_selection(input: &str) -> Option<(usize, usize, usize, usize)> {
    let text = input.trim();
    if let Some((start, end)) = text.split_once(':') {
        let (anchor_col, anchor_row) = parse_cell_address(start)?;
        let (active_col, active_row) = parse_cell_address(end)?;
        Some((anchor_col, anchor_row, active_col, active_row))
    } else {
        let (col, row) = parse_cell_address(text)?;
        Some((col, row, col, row))
    }
}

fn write_cell(sheet: &mut Sheet, col: usize, row: usize, cell: Cell) {
    if cell.is_blank() {
        sheet.cells.remove(&(col, row));
    } else {
        sheet.cells.insert((col, row), cell);
    }
}

fn cell_text(cells: &HashMap<(usize, usize), Cell>, col: usize, row: usize) -> &str {
    cells
        .get(&(col, row))
        .map(|cell| cell.text.as_str())
        .unwrap_or("")
}

/// How far past `col` left-aligned text may paint. Stops at the first neighbor
/// that has text, and never walks past `limit_col`.
fn overflow_last_col(
    cells: &HashMap<(usize, usize), Cell>,
    col: usize,
    row: usize,
    limit_col: usize,
) -> usize {
    let Some(cell) = cells.get(&(col, row)) else {
        return col;
    };
    if cell.text.is_empty() || cell.align != Align::Left {
        return col;
    }
    let mut last = col;
    let mut next = col + 1;
    while next <= limit_col && next < SHEET_COLUMNS {
        if !cell_text(cells, next, row).is_empty() {
            break;
        }
        last = next;
        next += 1;
    }
    last
}

/// A cell left of the viewport whose overflow still reaches `col_start`.
fn overflow_origin_left_of(
    cells: &HashMap<(usize, usize), Cell>,
    col_start: usize,
    row: usize,
    limit_col: usize,
) -> Option<usize> {
    if col_start == 0 {
        return None;
    }
    let mut col = col_start;
    let mut walked = 0usize;
    while col > 0 && walked < 64 {
        col -= 1;
        walked += 1;
        if cell_text(cells, col, row).is_empty() {
            continue;
        }
        let last = overflow_last_col(cells, col, row, limit_col);
        return (last >= col_start).then_some(col);
    }
    None
}

fn column_span_width(width_of: impl Fn(usize) -> f32, from: usize, to: usize) -> f32 {
    (from..=to).map(width_of).sum()
}

fn column_x_in_row(width_of: impl Fn(usize) -> f32, col: usize, col_start: usize) -> f32 {
    if col >= col_start {
        (col_start..col).map(width_of).sum()
    } else {
        -(col..col_start).map(width_of).sum::<f32>()
    }
}

fn tsv_escape(text: &str) -> String {
    if text.contains(['\t', '\n', '\r', '"']) {
        let mut escaped = String::from("\"");
        for ch in text.chars() {
            if ch == '"' {
                escaped.push('"');
            }
            escaped.push(ch);
        }
        escaped.push('"');
        escaped
    } else {
        text.to_string()
    }
}

fn cells_to_tsv(rows: &[Vec<Cell>]) -> String {
    rows.iter()
        .map(|line| {
            line.iter()
                .map(|cell| tsv_escape(&cell.text))
                .collect::<Vec<_>>()
                .join("\t")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn normalize_clipboard_text(text: &str) -> String {
    let mut text = text.replace("\r\n", "\n").replace('\r', "\n");
    while text.ends_with('\n') {
        text.pop();
    }
    text
}

fn clipboard_text_matches(system: &str, tsv: &str) -> bool {
    normalize_clipboard_text(system) == normalize_clipboard_text(tsv)
}

fn parse_tsv(text: &str) -> Vec<Vec<String>> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut chars = text.chars().peekable();
    let mut in_quotes = false;
    let mut saw_any = false;
    while let Some(ch) = chars.next() {
        saw_any = true;
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else if ch == '"' && field.is_empty() {
            in_quotes = true;
        } else if ch == '\t' {
            row.push(std::mem::take(&mut field));
        } else if ch == '\n' {
            row.push(std::mem::take(&mut field));
            rows.push(std::mem::take(&mut row));
        } else {
            field.push(ch);
        }
    }
    if saw_any || rows.is_empty() {
        row.push(field);
        rows.push(row);
    }
    if text.ends_with('\n')
        && rows.len() > 1
        && rows
            .last()
            .is_some_and(|line| line.len() == 1 && line[0].is_empty())
    {
        rows.pop();
    }
    rows
}

fn plain_cells(grid: &[Vec<String>]) -> Vec<Vec<Cell>> {
    grid.iter()
        .map(|line| {
            line.iter()
                .map(|text| Cell {
                    text: text.clone(),
                    ..Cell::default()
                })
                .collect()
        })
        .collect()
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
    clipboard: Option<ClipboardBlock>,
    formula: Entity<InputState>,
    name_box: Entity<InputState>,
    rename: Entity<InputState>,
    sheet_scroll: SheetScroll,
    grid_focus: FocusHandle,
    editing: bool,
    edit_snapshot: String,
    pending_edit: Option<HistoryEntry>,
    pending_resize: Option<HistoryEntry>,
    selecting: bool,
    renaming: Option<usize>,
    focus_rename: bool,
    rename_held: bool,
    last_tab_click: Option<(usize, Instant)>,
    confirm_delete: Option<usize>,
    drag_sheet: Option<usize>,
    undo: Vec<HistoryEntry>,
    redo: Vec<HistoryEntry>,
    next_sheet_id: usize,
    focus_grid: bool,
    focus_editor: bool,
    zoom: u16,
    zoom_dialog: bool,
    file_path: Option<PathBuf>,
    dirty: bool,
    unsaved: Option<PendingFile>,
    after_save: Option<PendingFile>,
    file_busy: bool,
    grid_drag: Option<GridDrag>,
    fill_source: Option<CellRange>,
    fill_cells: HashMap<(usize, usize), Cell>,
    fill_to: Option<(usize, usize)>,
    _subscriptions: Vec<Subscription>,
}

#[derive(Clone, Copy)]
enum GridDrag {
    ResizeCol {
        col: usize,
        start_x: f32,
        start_width: f32,
    },
    ResizeRow {
        row: usize,
        start_y: f32,
        start_height: f32,
    },
    Fill,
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
        let rename = cx.new(|cx| InputState::new(window, cx));
        let formula_subscription = cx.subscribe_in(
            &formula,
            window,
            |this, input, event, window, cx| match event {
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
            },
        );
        let name_subscription =
            cx.subscribe_in(
                &name_box,
                window,
                |this, _, event, window, cx| match event {
                    InputEvent::PressEnter { .. } | InputEvent::Blur => {
                        this.jump_from_name_box(window, cx);
                    }
                    _ => {}
                },
            );
        let rename_subscription = cx.subscribe_in(&rename, window, |this, _, event, window, cx| {
            match event {
                InputEvent::PressEnter { .. } => {
                    this.commit_rename(window, cx);
                }
                InputEvent::Blur => {
                    // The field is mounted before it receives focus. An early
                    // blur would otherwise close rename before typing starts.
                    if this.rename_held {
                        this.commit_rename(window, cx);
                    } else if this.renaming.is_some() {
                        this.focus_rename = true;
                        cx.notify();
                    }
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
            sheets: vec![Sheet::new(1, 1)],
            active_sheet: 0,
            next_sheet_number: 2,
            clipboard: None,
            formula,
            name_box,
            rename,
            sheet_scroll: SheetScroll::new(),
            grid_focus: cx.focus_handle(),
            editing: false,
            edit_snapshot: String::new(),
            pending_edit: None,
            pending_resize: None,
            selecting: false,
            renaming: None,
            focus_rename: false,
            rename_held: false,
            last_tab_click: None,
            confirm_delete: None,
            drag_sheet: None,
            undo: Vec::new(),
            redo: Vec::new(),
            next_sheet_id: 2,
            focus_grid: true,
            focus_editor: false,
            zoom: 100,
            zoom_dialog: false,
            file_path: None,
            dirty: false,
            unsaved: None,
            after_save: None,
            file_busy: false,
            grid_drag: None,
            fill_source: None,
            fill_cells: HashMap::new(),
            fill_to: None,
            _subscriptions: vec![
                formula_subscription,
                name_subscription,
                rename_subscription,
                tab_subscription,
            ],
        };
        let close_view = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            close_view
                .update(cx, |this, cx| this.request_close(window, cx))
                .unwrap_or(true)
        });
        app.refresh_title(window);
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

    fn selected_range(&self) -> CellRange {
        self.sheets[self.active_sheet].range()
    }

    fn sync_name_box(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (col, row) = self.selection();
        let address = self.selected_range().label(col, row);
        self.name_box.update(cx, |state, cx| {
            state.set_value(address, window, cx);
        });
    }

    fn snapshot(&self) -> HistoryEntry {
        HistoryEntry {
            sheets: self.sheets.clone(),
            active_sheet: self.active_sheet,
            next_sheet_number: self.next_sheet_number,
            next_sheet_id: self.next_sheet_id,
        }
    }

    fn record_undo(&mut self) {
        self.undo.push(self.snapshot());
        if self.undo.len() > 80 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.dirty = true;
    }

    fn restore(&mut self, entry: HistoryEntry, window: &mut Window, cx: &mut Context<Self>) {
        self.sheets = entry.sheets;
        self.active_sheet = entry.active_sheet.min(self.sheets.len().saturating_sub(1));
        self.next_sheet_number = entry.next_sheet_number;
        self.next_sheet_id = entry.next_sheet_id;
        self.editing = false;
        self.edit_snapshot.clear();
        self.pending_edit = None;
        self.pending_resize = None;
        self.selecting = false;
        self.renaming = None;
        self.rename_held = false;
        self.confirm_delete = None;
        self.drag_sheet = None;
        self.grid_drag = None;
        self.fill_source = None;
        self.fill_cells.clear();
        self.fill_to = None;
        self.zoom_dialog = false;
        self.sync_metrics();
        if let Some(ClipboardBlock {
            cut: Some(mark), ..
        }) = &self.clipboard
            && !self.sheets.iter().any(|sheet| sheet.id == mark.sheet_id)
        {
            self.clipboard = None;
        }
        load_scroll(&self.sheets[self.active_sheet], &self.sheet_scroll);
        self.write_formula_bar(window, cx);
        self.focus_grid = true;
        cx.notify();
    }

    fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing {
            self.cancel_edit(window, cx);
            return;
        }
        let Some(previous) = self.undo.pop() else {
            return;
        };
        self.redo.push(self.snapshot());
        self.dirty = true;
        self.restore(previous, window, cx);
    }

    fn redo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing {
            self.commit_edit(window, cx);
        }
        let Some(next) = self.redo.pop() else {
            return;
        };
        self.undo.push(self.snapshot());
        self.dirty = true;
        self.restore(next, window, cx);
    }

    fn select(&mut self, col: usize, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.place_selection(col, row, false, window, cx);
    }

    fn place_selection(
        &mut self,
        col: usize,
        row: usize,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing {
            self.commit_edit(window, cx);
        }
        let col = col.min(SHEET_COLUMNS - 1);
        let row = row.min(SHEET_ROWS - 1);
        let sheet = &mut self.sheets[self.active_sheet];
        sheet.selected_col = col;
        sheet.selected_row = row;
        if !extend {
            sheet.anchor_col = col;
            sheet.anchor_row = row;
        }
        self.notice = Notice::Ready;
        self.write_formula_bar(window, cx);
        self.reveal_selection();
        self.focus_grid = true;
        cx.notify();
    }

    fn begin_edit(
        &mut self,
        replacement: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.editing {
            self.edit_snapshot = self.selected_cell().text;
            self.pending_edit = Some(self.snapshot());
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
        self.set_selected_text(value.clone());
        self.editing = false;
        if value != self.edit_snapshot
            && let Some(previous) = self.pending_edit.take()
        {
            self.undo.push(previous);
            if self.undo.len() > 80 {
                self.undo.remove(0);
            }
            self.redo.clear();
            self.dirty = true;
        } else {
            self.pending_edit = None;
        }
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
        self.pending_edit = None;
        self.write_formula_bar(window, cx);
        self.focus_grid = true;
        self.focus_editor = false;
        cx.notify();
    }

    fn move_selection(
        &mut self,
        dcol: isize,
        drow: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_selection(dcol, drow, false, window, cx);
    }

    fn step_selection(
        &mut self,
        dcol: isize,
        drow: isize,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing {
            self.commit_edit(window, cx);
        }
        let (col, row) = self.selection();
        let next_col = col.saturating_add_signed(dcol).min(SHEET_COLUMNS - 1);
        let next_row = row.saturating_add_signed(drow).min(SHEET_ROWS - 1);
        self.place_selection(next_col, next_row, extend, window, cx);
    }

    fn jump_selection(
        &mut self,
        col: usize,
        row: usize,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.place_selection(col, row, extend, window, cx);
    }

    fn edge_cell(&self, dcol: isize, drow: isize) -> (usize, usize) {
        let sheet = &self.sheets[self.active_sheet];
        let (mut col, mut row) = self.selection();
        let filled = |col: usize, row: usize| {
            sheet
                .cells
                .get(&(col, row))
                .is_some_and(|cell| !cell.text.is_empty())
        };
        let step = |col: usize, row: usize| -> Option<(usize, usize)> {
            let next_col = col.checked_add_signed(dcol)?;
            let next_row = row.checked_add_signed(drow)?;
            if next_col >= SHEET_COLUMNS || next_row >= SHEET_ROWS {
                None
            } else {
                Some((next_col, next_row))
            }
        };
        let Some((next_col, next_row)) = step(col, row) else {
            return (col, row);
        };
        if filled(col, row) && filled(next_col, next_row) {
            col = next_col;
            row = next_row;
            while let Some((ahead_col, ahead_row)) = step(col, row) {
                if !filled(ahead_col, ahead_row) {
                    break;
                }
                col = ahead_col;
                row = ahead_row;
            }
        } else {
            col = next_col;
            row = next_row;
            while !filled(col, row) {
                let Some((ahead_col, ahead_row)) = step(col, row) else {
                    break;
                };
                col = ahead_col;
                row = ahead_row;
            }
        }
        (col, row)
    }

    fn row_end_col(&self, row: usize) -> usize {
        self.sheets[self.active_sheet]
            .cells
            .keys()
            .filter(|(_, cell_row)| *cell_row == row)
            .map(|(col, _)| *col)
            .max()
            .unwrap_or(0)
    }

    fn used_corner(&self) -> (usize, usize) {
        let mut col = 0;
        let mut row = 0;
        for (cell_col, cell_row) in self.sheets[self.active_sheet].cells.keys() {
            col = col.max(*cell_col);
            row = row.max(*cell_row);
        }
        (col, row)
    }

    fn begin_range_drag(
        &mut self,
        col: usize,
        row: usize,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.confirm_delete.is_some() || self.unsaved.is_some() {
            return;
        }
        self.selecting = true;
        self.place_selection(col, row, extend, window, cx);
    }

    fn drag_range_to(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.selecting {
            return;
        }
        let Some((col, row)) = self.sheet_scroll.cell_at(position, true) else {
            return;
        };
        let (active_col, active_row) = self.selection();
        if col == active_col && row == active_row {
            return;
        }
        self.place_selection(col, row, true, window, cx);
    }

    fn end_range_drag(&mut self) {
        self.selecting = false;
    }

    fn sync_metrics(&self) {
        let scale = zoom_scale(self.zoom);
        let sheet = &self.sheets[self.active_sheet];
        self.sheet_scroll.set_axes(
            sheet.col_axis().scaled(scale),
            sheet.row_axis().scaled(scale),
        );
    }

    fn zoom_factor(&self) -> f32 {
        zoom_scale(self.zoom)
    }

    fn heading_width(&self) -> f32 {
        HEADING_WIDTH * self.zoom_factor()
    }

    fn heading_height(&self) -> f32 {
        CELL_HEIGHT * self.zoom_factor()
    }

    fn display_col_width(&self, col: usize) -> f32 {
        self.sheets[self.active_sheet].col_width(col) * self.zoom_factor()
    }

    fn display_row_height(&self, row: usize) -> f32 {
        self.sheets[self.active_sheet].row_height(row) * self.zoom_factor()
    }

    fn set_zoom(&mut self, zoom: u16, window: &mut Window, cx: &mut Context<Self>) {
        let zoom = clamp_zoom(zoom);
        if zoom == self.zoom {
            self.zoom_dialog = false;
            self.notice = Notice::Ready;
            cx.notify();
            return;
        }
        let factor = zoom as f64 / self.zoom as f64;
        self.zoom = zoom;
        self.zoom_dialog = false;
        self.sync_metrics();
        self.sheet_scroll.scale_scroll(factor);
        self.notice = Notice::Ready;
        self.reveal_selection();
        self.focus_grid = true;
        cx.notify();
        let _ = window;
    }

    fn nudge_zoom(&mut self, delta: i16, window: &mut Window, cx: &mut Context<Self>) {
        let next = (self.zoom as i16 + delta).clamp(ZOOM_MIN as i16, ZOOM_MAX as i16) as u16;
        self.set_zoom(next, window, cx);
    }

    fn begin_col_resize(
        &mut self,
        col: usize,
        start_x: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.confirm_delete.is_some() || self.unsaved.is_some() || self.zoom_dialog {
            return;
        }
        if self.editing {
            self.commit_edit(window, cx);
        }
        self.pending_resize = Some(self.snapshot());
        self.selecting = false;
        self.grid_drag = Some(GridDrag::ResizeCol {
            col,
            start_x,
            start_width: self.sheets[self.active_sheet].col_width(col),
        });
        self.notice = Notice::Ready;
        cx.notify();
    }

    fn begin_row_resize(
        &mut self,
        row: usize,
        start_y: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.confirm_delete.is_some() || self.unsaved.is_some() || self.zoom_dialog {
            return;
        }
        if self.editing {
            self.commit_edit(window, cx);
        }
        self.pending_resize = Some(self.snapshot());
        self.selecting = false;
        self.grid_drag = Some(GridDrag::ResizeRow {
            row,
            start_y,
            start_height: self.sheets[self.active_sheet].row_height(row),
        });
        self.notice = Notice::Ready;
        cx.notify();
    }

    fn begin_fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirm_delete.is_some() || self.unsaved.is_some() || self.zoom_dialog {
            return;
        }
        if self.editing {
            self.commit_edit(window, cx);
        }
        let source = self.selected_range();
        let sheet = &self.sheets[self.active_sheet];
        let mut cells = HashMap::new();
        for row in source.min_row..=source.max_row {
            for col in source.min_col..=source.max_col {
                cells.insert(
                    (col, row),
                    sheet.cells.get(&(col, row)).cloned().unwrap_or_default(),
                );
            }
        }
        self.selecting = false;
        self.fill_source = Some(source);
        self.fill_cells = cells;
        self.fill_to = None;
        self.grid_drag = Some(GridDrag::Fill);
        self.notice = Notice::Ready;
        cx.notify();
    }

    fn fill_preview(&self) -> Option<CellRange> {
        let source = self.fill_source?;
        let (col, row) = self.fill_to?;
        let dest = source.union_point(col, row);
        if dest == source { None } else { Some(dest) }
    }

    fn on_pointer_drag(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.grid_drag {
            Some(GridDrag::ResizeCol {
                col,
                start_x,
                start_width,
            }) => {
                let scale = self.zoom_factor();
                let width = start_width + (position.x.as_f32() - start_x) / scale;
                self.sheets[self.active_sheet].set_col_width(col, width);
                self.sync_metrics();
                cx.notify();
            }
            Some(GridDrag::ResizeRow {
                row,
                start_y,
                start_height,
            }) => {
                let scale = self.zoom_factor();
                let height = start_height + (position.y.as_f32() - start_y) / scale;
                self.sheets[self.active_sheet].set_row_height(row, height);
                self.sync_metrics();
                cx.notify();
            }
            Some(GridDrag::Fill) => {
                let Some((col, row)) = self.sheet_scroll.cell_at(position, true) else {
                    return;
                };
                if self.fill_to == Some((col, row)) {
                    return;
                }
                self.fill_to = Some((col, row));
                cx.notify();
            }
            None => self.drag_range_to(position, window, cx),
        }
    }

    fn end_pointer_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let drag = self.grid_drag.take();
        self.end_range_drag();
        self.drag_sheet = None;
        match drag {
            Some(GridDrag::ResizeCol {
                col, start_width, ..
            }) => {
                let width = self.sheets[self.active_sheet].col_width(col);
                self.finish_resize((width - start_width).abs() >= 0.05);
                cx.notify();
            }
            Some(GridDrag::ResizeRow {
                row, start_height, ..
            }) => {
                let height = self.sheets[self.active_sheet].row_height(row);
                self.finish_resize((height - start_height).abs() >= 0.05);
                cx.notify();
            }
            Some(GridDrag::Fill) => {
                self.apply_fill(window, cx);
            }
            None => {}
        }
    }

    fn finish_resize(&mut self, changed: bool) {
        let Some(previous) = self.pending_resize.take() else {
            return;
        };
        if !changed {
            return;
        }
        self.undo.push(previous);
        if self.undo.len() > 80 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.dirty = true;
    }

    fn apply_fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let source = self.fill_source.take();
        let cells = std::mem::take(&mut self.fill_cells);
        let target = self.fill_to.take();
        let Some(source) = source else {
            return;
        };
        let Some((col, row)) = target else {
            cx.notify();
            return;
        };
        let dest = source.union_point(col, row);
        if dest == source {
            cx.notify();
            return;
        }
        self.record_undo();
        let writes = fill_copies(source, dest, &cells);
        let sheet = &mut self.sheets[self.active_sheet];
        for ((col, row), cell) in writes {
            write_cell(sheet, col, row, cell);
        }
        sheet.anchor_col = dest.min_col;
        sheet.anchor_row = dest.min_row;
        sheet.selected_col = dest.max_col;
        sheet.selected_row = dest.max_row;
        self.notice = Notice::Ready;
        self.write_formula_bar(window, cx);
        self.focus_grid = true;
        cx.notify();
    }

    fn reveal_selection(&self) {
        let (col, row) = self.selection();
        let (scroll_x, scroll_y, view_w, view_h) = self.sheet_scroll.origin();
        if view_w < 1. || view_h < 1. {
            return;
        }
        let (cols, rows) = self.sheet_scroll.axes();
        let left = cols.offset(col);
        let top = rows.offset(row);
        let right = left + cols.size(col) as f64;
        let bottom = top + rows.size(row) as f64;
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
        !self.backstage
            && self.renaming.is_none()
            && self.confirm_delete.is_none()
            && self.unsaved.is_none()
            && !self.zoom_dialog
            && !self.name_box.focus_handle(cx).is_focused(window)
    }

    fn jump_from_name_box(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.name_box.read(cx).value().to_string();
        if let Some((anchor_col, anchor_row, col, row)) = parse_selection(&typed) {
            if self.editing {
                self.commit_edit(window, cx);
            }
            let sheet = &mut self.sheets[self.active_sheet];
            sheet.anchor_col = anchor_col;
            sheet.anchor_row = anchor_row;
            sheet.selected_col = col;
            sheet.selected_row = row;
            self.notice = Notice::Ready;
            self.write_formula_bar(window, cx);
            self.reveal_selection();
            self.focus_grid = true;
            cx.notify();
        } else {
            self.sync_name_box(window, cx);
            self.focus_grid = true;
            cx.notify();
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        let command_key = modifiers.control || modifiers.platform;
        if command_key && self.unsaved.is_none() && self.confirm_delete.is_none() {
            let file_command = match key {
                "n" => Some(CommandId::NewWorkbook),
                "o" => Some(CommandId::OpenWorkbook),
                "s" if modifiers.shift => Some(CommandId::SaveWorkbookAs),
                "s" => Some(CommandId::SaveWorkbook),
                _ => None,
            };
            if let Some(command) = file_command {
                self.apply(command, window, cx);
                cx.stop_propagation();
                return;
            }
        }
        if self.unsaved.is_some() {
            if key == "escape" {
                self.cancel_unsaved(window, cx);
                cx.stop_propagation();
            } else if key == "enter" {
                self.save_then_continue(window, cx);
                cx.stop_propagation();
            }
            return;
        }
        if self.backstage {
            return;
        }
        let name_focused = self.name_box.focus_handle(cx).is_focused(window);
        let formula_focused = self.formula.focus_handle(cx).is_focused(window);
        let rename_focused = self.rename.focus_handle(cx).is_focused(window);

        if self.confirm_delete.is_some() {
            if key == "escape" {
                self.confirm_delete = None;
                self.focus_grid = true;
                cx.notify();
                cx.stop_propagation();
            } else if key == "enter" {
                self.finish_delete(window, cx);
                cx.stop_propagation();
            }
            return;
        }

        if self.zoom_dialog {
            if key == "escape" {
                self.zoom_dialog = false;
                self.focus_grid = true;
                cx.notify();
                cx.stop_propagation();
            }
            return;
        }

        if key == "escape" {
            if rename_focused || self.renaming.is_some() {
                self.renaming = None;
                self.rename_held = false;
                self.focus_grid = true;
                cx.notify();
            } else if name_focused {
                self.sync_name_box(window, cx);
                self.focus_grid = true;
                cx.notify();
            } else if self
                .clipboard
                .as_ref()
                .is_some_and(|clip| clip.cut.is_some())
                && !self.editing
            {
                if let Some(clip) = &mut self.clipboard {
                    clip.cut = None;
                }
                cx.notify();
            } else {
                self.cancel_edit(window, cx);
            }
            cx.stop_propagation();
            return;
        }

        if rename_focused {
            if key == "enter" {
                self.commit_rename(window, cx);
                cx.stop_propagation();
            }
            return;
        }

        if name_focused {
            if key == "enter" {
                self.jump_from_name_box(window, cx);
                cx.stop_propagation();
            }
            return;
        }

        if command_key && !formula_focused {
            match key {
                "z" if modifiers.shift => self.redo(window, cx),
                "z" => self.undo(window, cx),
                "y" => self.redo(window, cx),
                "c" => self.copy_selection(window, cx),
                "x" => self.cut_selection(window, cx),
                "v" => self.paste(window, cx),
                "home" => self.jump_selection(0, 0, modifiers.shift, window, cx),
                "end" => {
                    let (col, row) = self.used_corner();
                    self.jump_selection(col, row, modifiers.shift, window, cx);
                }
                "left" => {
                    let (col, row) = self.edge_cell(-1, 0);
                    self.jump_selection(col, row, modifiers.shift, window, cx);
                }
                "right" => {
                    let (col, row) = self.edge_cell(1, 0);
                    self.jump_selection(col, row, modifiers.shift, window, cx);
                }
                "up" => {
                    let (col, row) = self.edge_cell(0, -1);
                    self.jump_selection(col, row, modifiers.shift, window, cx);
                }
                "down" => {
                    let (col, row) = self.edge_cell(0, 1);
                    self.jump_selection(col, row, modifiers.shift, window, cx);
                }
                _ => return,
            }
            cx.notify();
            cx.stop_propagation();
            return;
        }

        // The formula field already emits PressEnter. Handling Enter here as
        // well would move the selection twice.
        if key == "enter" && !formula_focused {
            self.commit_edit(window, cx);
            let delta = if event.keystroke.modifiers.shift {
                -1
            } else {
                1
            };
            self.move_selection(0, delta, window, cx);
            cx.stop_propagation();
            return;
        }
        if key == "tab" || key == "Tab" {
            self.commit_edit(window, cx);
            let delta = if event.keystroke.modifiers.shift {
                -1
            } else {
                1
            };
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

        let extend = modifiers.shift;
        match key {
            "left" => self.step_selection(-1, 0, extend, window, cx),
            "right" => self.step_selection(1, 0, extend, window, cx),
            "up" => self.step_selection(0, -1, extend, window, cx),
            "down" => self.step_selection(0, 1, extend, window, cx),
            "home" => self.jump_selection(0, self.selection().1, extend, window, cx),
            "end" => {
                let row = self.selection().1;
                let col = self.row_end_col(row);
                self.jump_selection(col, row, extend, window, cx);
            }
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
            CommandId::Cut => self.cut_selection(window, cx),
            CommandId::Copy => self.copy_selection(window, cx),
            CommandId::ToggleBold => {
                self.format_range(window, cx, |cell, on| cell.bold = on, |cell| cell.bold)
            }
            CommandId::ToggleItalic => {
                self.format_range(window, cx, |cell, on| cell.italic = on, |cell| cell.italic)
            }
            CommandId::ToggleUnderline => self.format_range(
                window,
                cx,
                |cell, on| cell.underline = on,
                |cell| cell.underline,
            ),
            CommandId::Align(align) => self.align_range(align, window, cx),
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
            CommandId::Undo => self.undo(window, cx),
            CommandId::Redo => self.redo(window, cx),
            CommandId::Zoom => {
                self.zoom_dialog = true;
                self.notice = Notice::Ready;
            }
            CommandId::NewWorkbook => self.request_new(window, cx),
            CommandId::OpenWorkbook => self.request_open(window, cx),
            CommandId::SaveWorkbook => self.request_save(window, cx),
            CommandId::SaveWorkbookAs => self.request_save_as(window, cx),
            CommandId::CloseWorkbook => {
                if !self.request_close(window, cx) {
                    return;
                }
                window.remove_window();
            }
            CommandId::Unavailable => self.notice = Notice::Unavailable,
        }
        cx.notify();
    }

    fn each_selected(&self) -> impl Iterator<Item = (usize, usize)> {
        let range = self.selected_range();
        (range.min_row..=range.max_row)
            .flat_map(move |row| (range.min_col..=range.max_col).map(move |col| (col, row)))
    }

    fn format_range(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        mut set: impl FnMut(&mut Cell, bool),
        get: impl Fn(&Cell) -> bool,
    ) {
        if self.editing {
            self.commit_edit(window, cx);
        }
        let cells: Vec<(usize, usize)> = self.each_selected().collect();
        let all_on = cells.iter().all(|&(col, row)| {
            get(self.sheets[self.active_sheet]
                .cells
                .get(&(col, row))
                .unwrap_or(&Cell::default()))
        });
        self.record_undo();
        for (col, row) in cells {
            let sheet = &mut self.sheets[self.active_sheet];
            let mut cell = sheet.cells.get(&(col, row)).cloned().unwrap_or_default();
            set(&mut cell, !all_on);
            write_cell(sheet, col, row, cell);
        }
        self.write_formula_bar(window, cx);
    }

    fn align_range(&mut self, align: Align, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing {
            self.commit_edit(window, cx);
        }
        self.record_undo();
        let cells: Vec<(usize, usize)> = self.each_selected().collect();
        for (col, row) in cells {
            let sheet = &mut self.sheets[self.active_sheet];
            let mut cell = sheet.cells.get(&(col, row)).cloned().unwrap_or_default();
            cell.align = align;
            write_cell(sheet, col, row, cell);
        }
        self.write_formula_bar(window, cx);
    }

    fn copy_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing {
            self.commit_edit(window, cx);
        }
        let block = self.capture_range(None);
        cx.write_to_clipboard(ClipboardItem::new_string(block.tsv.clone()));
        self.clipboard = Some(block);
        self.notice = Notice::Ready;
        cx.notify();
    }

    fn cut_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing {
            self.commit_edit(window, cx);
        }
        let sheet_id = self.sheets[self.active_sheet].id;
        let range = self.selected_range();
        let block = self.capture_range(Some(CutMark { sheet_id, range }));
        cx.write_to_clipboard(ClipboardItem::new_string(block.tsv.clone()));
        self.clipboard = Some(block);
        self.notice = Notice::Ready;
        cx.notify();
    }

    fn capture_range(&self, cut: Option<CutMark>) -> ClipboardBlock {
        let range = self.selected_range();
        let sheet = &self.sheets[self.active_sheet];
        let mut rows = Vec::new();
        for row in range.min_row..=range.max_row {
            let mut line = Vec::new();
            for col in range.min_col..=range.max_col {
                line.push(sheet.cells.get(&(col, row)).cloned().unwrap_or_default());
            }
            rows.push(line);
        }
        let tsv = cells_to_tsv(&rows);
        ClipboardBlock { rows, cut, tsv }
    }

    fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing {
            self.commit_edit(window, cx);
        }
        let system = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .map(|text| normalize_clipboard_text(&text));
        let own = self.clipboard.clone();
        let use_own = match (&system, &own) {
            (Some(text), Some(block)) => clipboard_text_matches(text, &block.tsv),
            (None, Some(_)) => true,
            _ => false,
        };
        if use_own {
            let Some(block) = own else {
                self.notice = Notice::Unavailable;
                return;
            };
            self.paste_block(block, true, window, cx);
            return;
        }
        let Some(text) = system else {
            self.notice = Notice::Unavailable;
            return;
        };
        if let Some(clip) = &mut self.clipboard {
            clip.cut = None;
        }
        let grid = parse_tsv(&text);
        self.paste_plain(grid, window, cx);
    }

    fn paste_block(
        &mut self,
        block: ClipboardBlock,
        honor_cut: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.record_undo();
        let range = self.selected_range();
        let origin_col = range.min_col;
        let origin_row = range.min_row;
        if honor_cut && let Some(mark) = block.cut {
            if let Some(sheet) = self
                .sheets
                .iter_mut()
                .find(|sheet| sheet.id == mark.sheet_id)
            {
                for row in mark.range.min_row..=mark.range.max_row {
                    for col in mark.range.min_col..=mark.range.max_col {
                        sheet.cells.remove(&(col, row));
                    }
                }
            }
            if let Some(clip) = &mut self.clipboard {
                clip.cut = None;
            }
        }
        self.write_block(origin_col, origin_row, &block.rows);
        self.notice = Notice::Ready;
        self.write_formula_bar(window, cx);
        cx.notify();
    }

    fn paste_plain(&mut self, grid: Vec<Vec<String>>, window: &mut Window, cx: &mut Context<Self>) {
        if grid.is_empty() {
            self.notice = Notice::Unavailable;
            return;
        }
        self.record_undo();
        let range = self.selected_range();
        let single = grid.len() == 1 && grid.first().is_some_and(|line| line.len() == 1);
        if single && !range.is_single() {
            let text = grid[0][0].clone();
            for row in range.min_row..=range.max_row {
                for col in range.min_col..=range.max_col {
                    let sheet = &mut self.sheets[self.active_sheet];
                    let mut cell = sheet.cells.get(&(col, row)).cloned().unwrap_or_default();
                    cell.text = text.clone();
                    write_cell(sheet, col, row, cell);
                }
            }
        } else {
            self.write_block(range.min_col, range.min_row, &plain_cells(&grid));
        }
        self.notice = Notice::Ready;
        self.write_formula_bar(window, cx);
        cx.notify();
    }

    fn write_block(&mut self, origin_col: usize, origin_row: usize, rows: &[Vec<Cell>]) {
        let sheet = &mut self.sheets[self.active_sheet];
        for (row_offset, line) in rows.iter().enumerate() {
            for (col_offset, cell) in line.iter().enumerate() {
                let col = origin_col + col_offset;
                let row = origin_row + row_offset;
                if col < SHEET_COLUMNS && row < SHEET_ROWS {
                    write_cell(sheet, col, row, cell.clone());
                }
            }
        }
        let height = rows.len().saturating_sub(1);
        let width = rows
            .first()
            .map(|line| line.len().saturating_sub(1))
            .unwrap_or(0);
        sheet.anchor_col = origin_col;
        sheet.anchor_row = origin_row;
        sheet.selected_col = (origin_col + width).min(SHEET_COLUMNS - 1);
        sheet.selected_row = (origin_row + height).min(SHEET_ROWS - 1);
    }

    fn set_locale(&mut self, locale: Locale, window: &mut Window, cx: &mut Context<Self>) {
        self.locale = locale;
        self.notice = Notice::Ready;
        self.refresh_title(window);
        self.formula.update(cx, |state, cx| {
            state.set_placeholder(text(locale, Message::FormulaPlaceholder), window, cx);
        });
    }

    fn add_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing {
            self.commit_edit(window, cx);
        }
        self.record_undo();
        let number = self.next_sheet_number;
        let id = self.next_sheet_id;
        self.next_sheet_number += 1;
        self.next_sheet_id += 1;
        self.sheets.push(Sheet::new(id, number));
        let index = self.sheets.len() - 1;
        save_scroll(&mut self.sheets[self.active_sheet], &self.sheet_scroll);
        self.active_sheet = index;
        self.sync_metrics();
        load_scroll(&self.sheets[self.active_sheet], &self.sheet_scroll);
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
        if index != self.active_sheet {
            save_scroll(&mut self.sheets[self.active_sheet], &self.sheet_scroll);
            self.active_sheet = index;
            self.sync_metrics();
            load_scroll(&self.sheets[self.active_sheet], &self.sheet_scroll);
        }
        // Keep the range that belongs to this sheet. `select` would collapse it
        // to the active cell.
        self.notice = Notice::Ready;
        self.write_formula_bar(window, cx);
        self.reveal_selection();
        self.focus_grid = true;
        cx.notify();
    }

    fn command_active(&self, command: CommandId) -> bool {
        match command {
            CommandId::ToggleBold => self.range_flag(|cell| cell.bold),
            CommandId::ToggleItalic => self.range_flag(|cell| cell.italic),
            CommandId::ToggleUnderline => self.range_flag(|cell| cell.underline),
            CommandId::Align(align) => self.range_flag(|cell| cell.align == align),
            CommandId::ToggleFormulaBar => self.show_formula_bar,
            CommandId::ToggleGridlines => self.show_gridlines,
            CommandId::ToggleHeadings => self.show_headings,
            CommandId::SetLocale(locale) => self.locale == locale,
            _ => false,
        }
    }

    fn range_flag(&self, flag: impl Fn(&Cell) -> bool) -> bool {
        self.each_selected().all(|(col, row)| {
            flag(
                self.sheets[self.active_sheet]
                    .cells
                    .get(&(col, row))
                    .unwrap_or(&Cell::default()),
            )
        })
    }

    fn command_disabled(&self, command: CommandId) -> bool {
        match command {
            CommandId::Unavailable => true,
            CommandId::Undo => self.undo.is_empty() && !self.editing,
            CommandId::Redo => self.redo.is_empty(),
            _ => false,
        }
    }

    fn sheet_label(&self, sheet: &Sheet) -> String {
        if sheet.name.is_empty() {
            format!("{} {}", text(self.locale, Message::Sheet), sheet.number)
        } else {
            sheet.name.clone()
        }
    }

    fn start_rename(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.sheets.len() {
            return;
        }
        let label = self.sheet_label(&self.sheets[index]);
        self.renaming = Some(index);
        self.rename_held = false;
        self.rename.update(cx, |state, cx| {
            state.set_value(label, window, cx);
        });
        self.focus_rename = true;
        self.focus_grid = false;
        self.open_sheet(index, window, cx);
        self.focus_grid = false;
        cx.notify();
    }

    fn commit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.renaming.take() else {
            return;
        };
        if index >= self.sheets.len() {
            return;
        }
        let typed = self.rename.read(cx).value().trim().to_string();
        let current = self.sheet_label(&self.sheets[index]);
        if !typed.is_empty() && typed != current {
            self.record_undo();
            self.sheets[index].name = typed;
        }
        self.rename_held = false;
        self.focus_grid = true;
        cx.notify();
        let _ = window;
    }

    fn request_delete(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.sheets.len() < 2 || index >= self.sheets.len() {
            return;
        }
        if self.sheets[index].has_content() {
            self.confirm_delete = Some(index);
            cx.notify();
        } else {
            self.confirm_delete = Some(index);
            self.finish_delete(window, cx);
        }
    }

    fn finish_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.confirm_delete.take() else {
            return;
        };
        if self.sheets.len() < 2 || index >= self.sheets.len() {
            return;
        }
        if self.editing {
            self.commit_edit(window, cx);
        }
        self.record_undo();
        save_scroll(&mut self.sheets[self.active_sheet], &self.sheet_scroll);
        let removed_id = self.sheets[index].id;
        self.sheets.remove(index);
        if self.active_sheet > index || self.active_sheet >= self.sheets.len() {
            self.active_sheet = self
                .active_sheet
                .saturating_sub(1)
                .min(self.sheets.len() - 1);
        }
        if let Some(clip) = &self.clipboard
            && clip.cut.is_some_and(|mark| mark.sheet_id == removed_id)
        {
            self.clipboard = None;
        }
        self.sync_metrics();
        load_scroll(&self.sheets[self.active_sheet], &self.sheet_scroll);
        self.notice = Notice::Ready;
        self.write_formula_bar(window, cx);
        self.reveal_selection();
        self.focus_grid = true;
        cx.notify();
    }

    fn reorder_sheet(
        &mut self,
        from: usize,
        to: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if from == to || from >= self.sheets.len() || to >= self.sheets.len() {
            return;
        }
        if self.editing {
            self.commit_edit(window, cx);
        }
        self.record_undo();
        save_scroll(&mut self.sheets[self.active_sheet], &self.sheet_scroll);
        let active_id = self.sheets[self.active_sheet].id;
        let sheet = self.sheets.remove(from);
        self.sheets.insert(to, sheet);
        self.active_sheet = self
            .sheets
            .iter()
            .position(|sheet| sheet.id == active_id)
            .unwrap_or(0);
        self.sync_metrics();
        load_scroll(&self.sheets[self.active_sheet], &self.sheet_scroll);
        self.focus_grid = true;
        cx.notify();
    }

    fn delete_dialog(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let locale = self.locale;
        div()
            .id("delete-sheet-overlay")
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui_kit::rgba(0x32313066))
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .on_mouse_up(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .w(px(360.))
                    .p(px(18.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .rounded(px(6.))
                    .bg(rgb(WHITE))
                    .border_1()
                    .border_color(rgb(LINE))
                    .child(
                        div()
                            .text_size(px(16.))
                            .child(text(locale, Message::DeleteSheetTitle)),
                    )
                    .child(
                        div()
                            .text_color(rgb(MUTED))
                            .child(text(locale, Message::DeleteSheetBody)),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(dialog_button(
                                "cancel-delete",
                                text(locale, Message::Cancel),
                                false,
                                entity.clone(),
                            ))
                            .child(dialog_button(
                                "confirm-delete",
                                text(locale, Message::Delete),
                                true,
                                entity,
                            )),
                    ),
            )
    }

    fn notice_text(&self) -> &'static str {
        match self.notice {
            Notice::Ready => text(self.locale, Message::Ready),
            Notice::Unavailable => text(self.locale, Message::Unavailable),
            Notice::Saved => text(self.locale, Message::Saved),
            Notice::Opened => text(self.locale, Message::Opened),
            Notice::OpenFailed => text(self.locale, Message::OpenFailed),
            Notice::SaveFailed => text(self.locale, Message::SaveFailed),
            Notice::DialogFailed => text(self.locale, Message::DialogFailed),
        }
    }

    fn document_name(&self) -> String {
        if let Some(path) = &self.file_path
            && let Some(name) = path.file_name()
        {
            return name.to_string_lossy().into_owned();
        }
        text(self.locale, Message::WindowTitle)
            .split(" - ")
            .next()
            .unwrap_or("Book1")
            .to_string()
    }

    fn window_title(&self) -> String {
        let name = self.document_name();
        if self.dirty {
            format!("{name}* - Cifra")
        } else {
            format!("{name} - Cifra")
        }
    }

    fn refresh_title(&self, window: &mut Window) {
        window.set_window_title(&self.window_title());
    }

    fn dialog_directory(&self) -> PathBuf {
        if let Some(path) = &self.file_path
            && let Some(parent) = path.parent()
            && parent.is_dir()
        {
            return parent.to_path_buf();
        }
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_dir())
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."))
    }

    fn suggested_name(&self) -> String {
        if let Some(path) = &self.file_path
            && let Some(name) = path.file_name()
        {
            return name.to_string_lossy().into_owned();
        }
        format!("{}.{}", self.document_name(), workbook::EXTENSION)
    }

    fn prepare_document_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing {
            self.commit_edit(window, cx);
        }
        if self.renaming.is_some() {
            self.commit_rename(window, cx);
        }
    }

    fn request_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.file_busy || self.unsaved.is_some() {
            return;
        }
        self.prepare_document_change(window, cx);
        if self.dirty {
            self.unsaved = Some(PendingFile::New);
            self.backstage = false;
            cx.notify();
            return;
        }
        self.reset_workbook(window, cx);
    }

    fn request_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.file_busy || self.unsaved.is_some() {
            return;
        }
        self.prepare_document_change(window, cx);
        if self.dirty {
            self.unsaved = Some(PendingFile::Open);
            self.backstage = false;
            cx.notify();
            return;
        }
        self.start_open_dialog(window, cx);
    }

    fn request_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.file_busy || self.unsaved.is_some() {
            return;
        }
        self.prepare_document_change(window, cx);
        if let Some(path) = self.file_path.clone() {
            self.write_workbook(path, window, cx);
        } else {
            self.start_save_dialog(window, cx);
        }
    }

    fn request_save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.file_busy || self.unsaved.is_some() {
            return;
        }
        self.prepare_document_change(window, cx);
        self.start_save_dialog(window, cx);
    }

    /// Returns true when the window may close immediately.
    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.unsaved.is_some() {
            return false;
        }
        self.prepare_document_change(window, cx);
        if self.dirty {
            self.unsaved = Some(PendingFile::Close);
            self.backstage = false;
            cx.notify();
            false
        } else {
            true
        }
    }

    fn cancel_unsaved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.unsaved = None;
        self.after_save = None;
        self.focus_grid = true;
        self.refresh_title(window);
        cx.notify();
    }

    fn discard_unsaved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pending = self.unsaved.take();
        // Keep the edits, and the unsaved mark, until another file actually opens.
        // Cancelling that dialog leaves the current workbook dirty.
        if pending != Some(PendingFile::Open) {
            self.dirty = false;
        }
        self.continue_pending(pending, window, cx);
    }

    fn save_then_continue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pending = self.unsaved;
        self.prepare_document_change(window, cx);
        if let Some(path) = self.file_path.clone() {
            if self.write_workbook(path, window, cx) {
                self.unsaved = None;
                self.continue_pending(pending, window, cx);
            }
        } else {
            self.after_save = pending;
            self.unsaved = None;
            self.start_save_dialog(window, cx);
        }
    }

    fn continue_pending(
        &mut self,
        pending: Option<PendingFile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match pending {
            Some(PendingFile::Open) => self.start_open_dialog(window, cx),
            Some(PendingFile::New) => self.reset_workbook(window, cx),
            Some(PendingFile::Close) => window.remove_window(),
            None => {
                self.focus_grid = true;
                cx.notify();
            }
        }
    }

    fn reset_workbook(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sheets = vec![Sheet::new(1, 1)];
        self.active_sheet = 0;
        self.next_sheet_number = 2;
        self.next_sheet_id = 2;
        self.file_path = None;
        self.dirty = false;
        self.clear_document_ui(window, cx);
        self.notice = Notice::Ready;
        self.backstage = false;
        self.refresh_title(window);
        cx.notify();
    }

    fn adopt_workbook(
        &mut self,
        loaded: workbook::LoadedWorkbook,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sheets = loaded.sheets;
        self.active_sheet = loaded.active_sheet;
        self.next_sheet_number = loaded.next_sheet_number;
        self.next_sheet_id = loaded.next_sheet_id;
        self.file_path = Some(path);
        self.dirty = false;
        self.clear_document_ui(window, cx);
        self.notice = Notice::Opened;
        self.backstage = false;
        self.refresh_title(window);
        cx.notify();
    }

    fn clear_document_ui(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = false;
        self.edit_snapshot.clear();
        self.pending_edit = None;
        self.pending_resize = None;
        self.selecting = false;
        self.renaming = None;
        self.rename_held = false;
        self.confirm_delete = None;
        self.drag_sheet = None;
        self.grid_drag = None;
        self.fill_source = None;
        self.fill_cells.clear();
        self.fill_to = None;
        self.zoom_dialog = false;
        self.undo.clear();
        self.redo.clear();
        self.clipboard = None;
        save_scroll(&mut self.sheets[self.active_sheet], &self.sheet_scroll);
        self.sheets[self.active_sheet].scroll_x = 0.;
        self.sheets[self.active_sheet].scroll_y = 0.;
        self.sync_metrics();
        load_scroll(&self.sheets[self.active_sheet], &self.sheet_scroll);
        self.write_formula_bar(window, cx);
        self.focus_grid = true;
    }

    fn write_workbook(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match workbook::save(&path, &self.sheets, self.active_sheet) {
            Ok(()) => {
                self.file_path = Some(path);
                self.dirty = false;
                self.notice = Notice::Saved;
                self.backstage = false;
                self.refresh_title(window);
                self.focus_grid = true;
                cx.notify();
                true
            }
            Err(_) => {
                self.notice = Notice::SaveFailed;
                self.after_save = None;
                cx.notify();
                false
            }
        }
    }

    fn start_open_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.file_busy {
            return;
        }
        self.file_busy = true;
        self.backstage = false;
        let prompt = text(self.locale, Message::Open).to_string();
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(prompt.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = receiver.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.file_busy = false;
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.into_iter().next() {
                            match workbook::load(&path) {
                                Ok(loaded) => this.adopt_workbook(loaded, path, window, cx),
                                Err(_) => {
                                    this.notice = Notice::OpenFailed;
                                    cx.notify();
                                }
                            }
                        }
                    }
                    Ok(Ok(None)) => {
                        this.focus_grid = true;
                        cx.notify();
                    }
                    Ok(Err(_)) | Err(_) => {
                        this.notice = Notice::DialogFailed;
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn start_save_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.file_busy {
            return;
        }
        self.file_busy = true;
        self.backstage = false;
        let directory = self.dialog_directory();
        let suggested = self.suggested_name();
        let receiver = cx.prompt_for_new_path(&directory, Some(&suggested));
        cx.spawn_in(window, async move |this, cx| {
            let result = receiver.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.file_busy = false;
                match result {
                    Ok(Ok(Some(path))) => {
                        let path = workbook::with_extension(path);
                        if this.write_workbook(path, window, cx) {
                            let pending = this.after_save.take();
                            if pending.is_some() {
                                this.continue_pending(pending, window, cx);
                            }
                        }
                    }
                    Ok(Ok(None)) => {
                        if let Some(pending) = this.after_save.take() {
                            this.unsaved = Some(pending);
                        }
                        this.focus_grid = true;
                        cx.notify();
                    }
                    Ok(Err(_)) | Err(_) => {
                        if let Some(pending) = this.after_save.take() {
                            this.unsaved = Some(pending);
                        }
                        this.notice = Notice::DialogFailed;
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn unsaved_dialog(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let locale = self.locale;
        div()
            .id("unsaved-overlay")
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui_kit::rgba(0x32313066))
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .on_mouse_up(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .w(px(380.))
                    .p(px(18.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .rounded(px(6.))
                    .bg(rgb(WHITE))
                    .border_1()
                    .border_color(rgb(LINE))
                    .child(
                        div()
                            .text_size(px(16.))
                            .child(text(locale, Message::SaveChangesTitle)),
                    )
                    .child(
                        div()
                            .text_color(rgb(MUTED))
                            .child(text(locale, Message::SaveChangesBody)),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(unsaved_button(
                                "unsaved-cancel",
                                text(locale, Message::Cancel),
                                UnsavedChoice::Cancel,
                                entity.clone(),
                            ))
                            .child(unsaved_button(
                                "unsaved-discard",
                                text(locale, Message::DontSave),
                                UnsavedChoice::Discard,
                                entity.clone(),
                            ))
                            .child(unsaved_button(
                                "unsaved-save",
                                text(locale, Message::Save),
                                UnsavedChoice::Save,
                                entity,
                            )),
                    ),
            )
    }
}

impl Render for SpreadsheetApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.renaming.is_some() && self.rename.focus_handle(cx).is_focused(window) {
            self.rename_held = true;
        }
        if self.focus_rename {
            self.focus_rename = false;
            let handle = self.rename.focus_handle(cx);
            window.on_next_frame(move |window, cx| {
                window.focus(&handle, cx);
            });
        } else if self.focus_editor {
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
        self.refresh_title(window);
        let locale = self.locale;
        let entity = cx.entity();
        div()
            .id("cifra")
            .track_focus(&self.grid_focus)
            .relative()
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
            .on_mouse_move({
                let entity = entity.clone();
                move |event: &MouseMoveEvent, window, cx| {
                    if event.dragging() {
                        entity.update(cx, |this, cx| {
                            this.on_pointer_drag(event.position, window, cx);
                        });
                    }
                }
            })
            .on_mouse_up(MouseButton::Left, {
                let entity = entity.clone();
                move |_, window, cx| {
                    entity.update(cx, |this, cx| {
                        this.end_pointer_drag(window, cx);
                    });
                }
            })
            .on_mouse_up_out(MouseButton::Left, {
                let entity = entity.clone();
                move |_, window, cx| {
                    entity.update(cx, |this, cx| {
                        this.end_pointer_drag(window, cx);
                    });
                }
            })
            .child(div().h(px(3.)).w_full().bg(rgb(GREEN)))
            .child(self.tab_strip(cx))
            .child(self.body(cx))
            .child(self.status_bar(locale, cx))
            .when(self.confirm_delete.is_some(), |this| {
                this.child(self.delete_dialog(cx))
            })
            .when(self.unsaved.is_some(), |this| {
                this.child(self.unsaved_dialog(cx))
            })
            .when(self.zoom_dialog, |this| this.child(self.zoom_dialog(cx)))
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
            .when(self.show_formula_bar, |this| {
                this.child(self.formula_bar(cx))
            })
            .child(self.grid(cx))
            .child(self.sheet_tabs(cx))
            .into_any_element()
    }

    fn backstage_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let locale = self.locale;
        let commands = [
            (Message::New, "file-new", CommandId::NewWorkbook),
            (Message::Open, "file-open", CommandId::OpenWorkbook),
            (Message::Save, "file-save", CommandId::SaveWorkbook),
            (Message::SaveAs, "file-save-as", CommandId::SaveWorkbookAs),
            (Message::Print, "file-print", CommandId::Unavailable),
            (Message::Close, "file-close", CommandId::CloseWorkbook),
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
                    .children(commands.map(|(label, id, command)| {
                        backstage_item(
                            id,
                            text(locale, label).to_string(),
                            false,
                            entity.clone(),
                            command,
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
                    .child(div().text_size(px(28.)).child(text(locale, Message::File)))
                    .child(
                        div()
                            .text_size(px(14.))
                            .text_color(rgb(MUTED))
                            .child(self.window_title()),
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
                div().h_full().flex().items_stretch().children(
                    groups(self.ribbon)
                        .iter()
                        .map(|group| self.ribbon_group(group, locale, entity.clone())),
                ),
            )
    }

    fn ribbon_group(
        &self,
        group: &Group,
        locale: Locale,
        entity: Entity<Self>,
    ) -> impl IntoElement {
        div()
            .h_full()
            .flex()
            .flex_col()
            .px(px(8.))
            .border_r_1()
            .border_color(rgb(LINE))
            .child(
                div().flex_1().flex().items_center().gap(px(4.)).children(
                    group
                        .items
                        .iter()
                        .map(|item| self.ribbon_button(item, locale, entity.clone())),
                ),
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
        let unavailable = self.command_disabled(command);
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
                    .w(px(132.))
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
        let (cols, rows) = self.sheet_scroll.axes();
        visible_window(scroll_x, scroll_y, view_w, view_h, &cols, &rows)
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
            column = column.child(self.column_headings(&visible, cx));
        }
        column.child(self.grid_body(&visible, cx))
    }

    fn column_headings(&self, visible: &VisibleWindow, cx: &mut Context<Self>) -> impl IntoElement {
        let (selected_col, _) = self.selection();
        let range = self.selected_range();
        let entity = cx.entity();
        let height = self.heading_height();
        let font = (11. * self.zoom_factor()).clamp(8., 22.);
        let mut labels = div().flex().flex_row().ml(px(-visible.col_slip));
        for col in visible.col_start..visible.col_start + visible.col_count {
            let width = self.display_col_width(col);
            let entity = entity.clone();
            labels = labels.child(
                div()
                    .id(("col-head", col))
                    .relative()
                    .w(px(width))
                    .h(px(height))
                    .flex_shrink_0()
                    .child(heading_box(
                        width,
                        height,
                        column_name(col),
                        col == selected_col,
                        col >= range.min_col && col <= range.max_col,
                        font,
                    ))
                    .child(
                        div()
                            .id(("col-resize", col))
                            .absolute()
                            .top(px(0.))
                            .right(px(0.))
                            .w(px(RESIZE_GRIP))
                            .h_full()
                            .cursor(CursorStyle::ResizeLeftRight)
                            .on_mouse_down(
                                MouseButton::Left,
                                move |event: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    entity.update(cx, |this, cx| {
                                        this.begin_col_resize(
                                            col,
                                            event.position.x.as_f32(),
                                            window,
                                            cx,
                                        );
                                    });
                                    window.refresh();
                                },
                            ),
                    ),
            );
        }
        div()
            .h(px(height))
            .flex()
            .flex_row()
            .child(heading_box(
                self.heading_width(),
                height,
                String::new(),
                false,
                false,
                font,
            ))
            .child(div().flex_1().h(px(height)).overflow_hidden().child(labels))
    }

    fn row_headings(&self, visible: &VisibleWindow, cx: &mut Context<Self>) -> impl IntoElement {
        let (_, selected_row) = self.selection();
        let range = self.selected_range();
        let entity = cx.entity();
        let width = self.heading_width();
        let font = (11. * self.zoom_factor()).clamp(8., 22.);
        let mut labels = div().flex().flex_col().mt(px(-visible.row_slip));
        for row in visible.row_start..visible.row_start + visible.row_count {
            let height = self.display_row_height(row);
            let entity = entity.clone();
            labels = labels.child(
                div()
                    .id(("row-head", row))
                    .relative()
                    .w(px(width))
                    .h(px(height))
                    .flex_shrink_0()
                    .child(heading_box(
                        width,
                        height,
                        (row + 1).to_string(),
                        row == selected_row,
                        row >= range.min_row && row <= range.max_row,
                        font,
                    ))
                    .child(
                        div()
                            .id(("row-resize", row))
                            .absolute()
                            .left(px(0.))
                            .bottom(px(0.))
                            .w_full()
                            .h(px(RESIZE_GRIP))
                            .cursor(CursorStyle::ResizeUpDown)
                            .on_mouse_down(
                                MouseButton::Left,
                                move |event: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    entity.update(cx, |this, cx| {
                                        this.begin_row_resize(
                                            row,
                                            event.position.y.as_f32(),
                                            window,
                                            cx,
                                        );
                                    });
                                    window.refresh();
                                },
                            ),
                    ),
            );
        }
        div().w(px(width)).overflow_hidden().child(labels)
    }

    fn grid_body(&self, visible: &VisibleWindow, cx: &mut Context<Self>) -> impl IntoElement {
        let mut row = div().flex().flex_row().flex_1().w_full().min_h(px(0.));
        if self.show_headings {
            row = row.child(self.row_headings(visible, cx));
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
            .when_some(self.fill_handle(cx), |this, handle| this.child(handle))
    }

    fn fill_handle(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if self.editing || self.backstage {
            return None;
        }
        let range = self.fill_preview().unwrap_or_else(|| self.selected_range());
        let (scroll_x, scroll_y, view_w, view_h) = self.sheet_scroll.origin();
        let (cols, rows) = self.sheet_scroll.axes();
        let size = (FILL_HANDLE * self.zoom_factor()).clamp(6., 14.);
        let x = cols.offset(range.max_col) + cols.size(range.max_col) as f64
            - scroll_x
            - size as f64 / 2.;
        let y = rows.offset(range.max_row) + rows.size(range.max_row) as f64
            - scroll_y
            - size as f64 / 2.;
        if x + size as f64 <= 0. || y + size as f64 <= 0. || x >= view_w || y >= view_h {
            return None;
        }
        let entity = cx.entity();
        let label = text(self.locale, Message::FillHandle);
        Some(
            div()
                .id("fill-handle")
                .absolute()
                .left(px(x as f32))
                .top(px(y as f32))
                .w(px(size))
                .h(px(size))
                .bg(rgb(GREEN))
                .border_1()
                .border_color(rgb(WHITE))
                .cursor(CursorStyle::Crosshair)
                .aria_label(label)
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    cx.stop_propagation();
                    entity.update(cx, |this, cx| {
                        this.begin_fill(window, cx);
                    });
                    window.refresh();
                }),
        )
    }

    fn visible_cells(&self, visible: &VisibleWindow, cx: &mut Context<Self>) -> impl IntoElement {
        let mut table = div().flex().flex_col();
        for row in visible.row_start..visible.row_start + visible.row_count {
            table = table.child(self.data_row(row, visible, cx));
        }
        table
    }

    fn data_row(
        &self,
        row: usize,
        visible: &VisibleWindow,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let entity = cx.entity();
        let (selected_col, selected_row) = self.selection();
        let range = self.selected_range();
        let sheet_index = self.active_sheet;
        let sheet_id = self.sheets[sheet_index].id;
        let show_gridlines = self.show_gridlines;
        let edit_in_cell = self.editing && !self.show_formula_bar;
        let cut_mark = self.clipboard.as_ref().and_then(|clip| clip.cut);
        let cells = &self.sheets[sheet_index].cells;
        let fill_preview = self.fill_preview();
        let width_scale = self.zoom_factor();
        let row_height = self.display_row_height(row);
        let font = (12. * width_scale).clamp(8., 28.);
        let pad = (4. * width_scale).clamp(2., 10.);

        let limit_col = (visible.col_start + visible.col_count)
            .saturating_sub(1)
            .min(SHEET_COLUMNS - 1);
        let width_of = |col: usize| self.display_col_width(col);
        let editing_cell = self.editing.then_some((selected_col, selected_row));

        let mut line = div().relative().h(px(row_height)).flex().flex_row();
        let mut overlays = Vec::new();
        if let Some(origin) = overflow_origin_left_of(cells, visible.col_start, row, limit_col)
            && editing_cell != Some((origin, row))
        {
            let last = overflow_last_col(cells, origin, row, limit_col);
            if last > origin
                && let Some(cell) = cells.get(&(origin, row))
            {
                overlays.push(overflow_overlay(
                    column_x_in_row(width_of, origin, visible.col_start),
                    column_span_width(width_of, origin, last),
                    row_height,
                    font,
                    pad,
                    cell.clone(),
                    cut_mark.is_some_and(|mark| {
                        mark.sheet_id == sheet_id && mark.range.contains(origin, row)
                    }),
                ));
            }
        }
        for col in visible.col_start..visible.col_start + visible.col_count {
            let cell = cells.get(&(col, row)).cloned().unwrap_or_default();
            let active = col == selected_col && row == selected_row;
            let in_range = range.contains(col, row)
                || fill_preview.is_some_and(|dest| dest.contains(col, row));
            let cut = cut_mark
                .is_some_and(|mark| mark.sheet_id == sheet_id && mark.range.contains(col, row));
            let edges = RangeEdges {
                top: in_range && row == fill_preview.unwrap_or(range).min_row,
                bottom: in_range && row == fill_preview.unwrap_or(range).max_row,
                left: in_range && col == fill_preview.unwrap_or(range).min_col,
                right: in_range && col == fill_preview.unwrap_or(range).max_col,
            };
            let last = overflow_last_col(cells, col, row, limit_col);
            let spill = last > col && editing_cell != Some((col, row));
            if spill {
                overlays.push(overflow_overlay(
                    column_x_in_row(width_of, col, visible.col_start),
                    column_span_width(width_of, col, last),
                    row_height,
                    font,
                    pad,
                    cell.clone(),
                    cut,
                ));
            }
            line = line.child(data_cell(
                sheet_index,
                col,
                row,
                cell,
                active,
                in_range,
                edges,
                cut,
                edit_in_cell && active,
                spill,
                show_gridlines,
                self.display_col_width(col),
                row_height,
                font,
                pad,
                self.formula.clone(),
                entity.clone(),
            ));
        }
        line.children(overlays)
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
                        let label = self.sheet_label(sheet);
                        let renaming = self.renaming == Some(index);
                        let can_delete = self.sheets.len() > 1;
                        let entity = entity.clone();
                        let rename = self.rename.clone();
                        let mut tab = div()
                            .id(("sheet-tab", index))
                            .h(px(24.))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .rounded_tl(px(4.))
                            .rounded_tr(px(4.))
                            .whitespace_nowrap()
                            .bg(rgb(if selected { WHITE } else { CANVAS }))
                            .text_color(rgb(if selected { GREEN } else { INK }))
                            .border_t_1()
                            .border_color(rgb(if selected { GREEN } else { CANVAS }))
                            .hover(|style| style.bg(rgb(if selected { WHITE } else { HOVER })))
                            .on_mouse_down(MouseButton::Left, {
                                let entity = entity.clone();
                                move |event: &MouseDownEvent, window, cx| {
                                    entity.update(cx, |this, cx| {
                                        this.drag_sheet = Some(index);
                                        let now = Instant::now();
                                        let repeated =
                                            this.last_tab_click.is_some_and(|(prev, at)| {
                                                prev == index
                                                    && now.duration_since(at)
                                                        <= Duration::from_millis(450)
                                            });
                                        this.last_tab_click = Some((index, now));
                                        if event.click_count >= 2 || repeated {
                                            this.last_tab_click = None;
                                            this.start_rename(index, window, cx);
                                        } else {
                                            this.open_sheet(index, window, cx);
                                        }
                                    });
                                }
                            })
                            .on_mouse_up(MouseButton::Left, {
                                let entity = entity.clone();
                                move |_, window, cx| {
                                    entity.update(cx, |this, cx| {
                                        if let Some(from) = this.drag_sheet.take() {
                                            this.reorder_sheet(from, index, window, cx);
                                        }
                                    });
                                }
                            });
                        if renaming {
                            tab = tab.w(px(120.)).child(
                                Input::new(&rename)
                                    .small()
                                    .appearance(false)
                                    .w_full()
                                    .aria_label(text(locale, Message::RenameSheet)),
                            );
                        } else {
                            tab = tab.child(label);
                        }
                        if can_delete && !renaming {
                            let delete_label = text(locale, Message::DeleteSheet);
                            tab = tab.child(
                                div()
                                    .id(("delete-sheet", index))
                                    .w(px(16.))
                                    .h(px(16.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(3.))
                                    .text_color(rgb(MUTED))
                                    .aria_label(delete_label)
                                    .hover(|style| style.bg(rgb(HOVER)))
                                    .child("×")
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click({
                                        let entity = entity.clone();
                                        move |_, window, cx| {
                                            entity.update(cx, |this, cx| {
                                                this.request_delete(index, window, cx);
                                            });
                                            window.refresh();
                                        }
                                    }),
                            );
                        }
                        tab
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
                            .on_click({
                                let entity = entity.clone();
                                move |_, window, cx| {
                                    entity.update(cx, |this, cx| {
                                        let next = match this.locale {
                                            Locale::English => Locale::Spanish,
                                            Locale::Spanish => Locale::English,
                                        };
                                        this.set_locale(next, window, cx);
                                        cx.notify();
                                    });
                                    window.refresh();
                                }
                            }),
                    )
                    .child(self.zoom_controls(locale, entity)),
            )
    }

    fn zoom_controls(&self, locale: Locale, entity: Entity<Self>) -> impl IntoElement {
        let percent = format!("{}%", self.zoom);
        div()
            .flex()
            .items_center()
            .gap(px(2.))
            .child(zoom_step_button(
                "zoom-out",
                "−",
                text(locale, Message::ZoomOut),
                self.zoom > ZOOM_MIN,
                entity.clone(),
                false,
            ))
            .child(
                div()
                    .id("status-zoom")
                    .px(px(6.))
                    .h(px(20.))
                    .flex()
                    .items_center()
                    .rounded(px(4.))
                    .aria_label(text(locale, Message::ZoomReset))
                    .hover(|style| style.bg(rgb(HOVER)))
                    .child(percent)
                    .on_click({
                        let entity = entity.clone();
                        move |_, window, cx| {
                            entity.update(cx, |this, cx| {
                                this.set_zoom(100, window, cx);
                            });
                            window.refresh();
                        }
                    }),
            )
            .child(zoom_step_button(
                "zoom-in",
                "+",
                text(locale, Message::ZoomIn),
                self.zoom < ZOOM_MAX,
                entity,
                true,
            ))
    }

    fn zoom_dialog(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let locale = self.locale;
        let current = self.zoom;
        div()
            .id("zoom-overlay")
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui_kit::rgba(0x32313066))
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .w(px(280.))
                    .p(px(18.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .rounded(px(6.))
                    .bg(rgb(WHITE))
                    .border_1()
                    .border_color(rgb(LINE))
                    .child(div().text_size(px(16.)).child(text(locale, Message::Zoom)))
                    .child(div().flex().flex_wrap().gap(px(6.)).children(
                        ZOOM_PRESETS.iter().copied().map(|preset| {
                            let selected = preset == current;
                            let entity = entity.clone();
                            div()
                                .id(("zoom-preset", preset as usize))
                                .h(px(28.))
                                .px(px(10.))
                                .flex()
                                .items_center()
                                .rounded(px(4.))
                                .bg(rgb(if selected { ACTIVE } else { CANVAS }))
                                .hover(|style| style.bg(rgb(HOVER)))
                                .child(format!("{preset}%"))
                                .on_click(move |_, window, cx| {
                                    entity.update(cx, |this, cx| {
                                        this.set_zoom(preset, window, cx);
                                    });
                                    window.refresh();
                                })
                        }),
                    ))
                    .child(
                        div().flex().justify_end().child(
                            div()
                                .id("zoom-close")
                                .h(px(28.))
                                .px(px(12.))
                                .flex()
                                .items_center()
                                .rounded(px(4.))
                                .bg(rgb(CANVAS))
                                .hover(|style| style.bg(rgb(HOVER)))
                                .child(text(locale, Message::Close))
                                .on_click({
                                    let entity = entity.clone();
                                    move |_, window, cx| {
                                        entity.update(cx, |this, cx| {
                                            this.zoom_dialog = false;
                                            this.focus_grid = true;
                                            cx.notify();
                                        });
                                        window.refresh();
                                    }
                                }),
                        ),
                    ),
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
        item.hover(|style| style.bg(rgb(GREEN_DARK)))
            .on_click(move |_, window, cx| {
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
        button = button
            .hover(|style| style.bg(rgb(HOVER)))
            .on_click(move |_, window, cx| {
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

fn heading_box(
    width: f32,
    height: f32,
    label: String,
    selected: bool,
    in_range: bool,
    font: f32,
) -> impl IntoElement {
    // A flex item shrinks by default. The header row is a few columns wider
    // than the viewport, so without this the letters get narrower than the
    // cells and the grid drifts out from under them.
    let (background, ink) = if selected {
        (GREEN, WHITE)
    } else if in_range {
        (RANGE, GREEN_DARK)
    } else {
        (CANVAS, MUTED)
    };
    div()
        .w(px(width))
        .h(px(height))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(background))
        .text_color(rgb(ink))
        .border_r_1()
        .border_b_1()
        .border_color(rgb(GRID))
        .text_size(px(font))
        .child(label)
}

fn zoom_step_button(
    id: &'static str,
    mark: &'static str,
    label: &'static str,
    enabled: bool,
    entity: Entity<SpreadsheetApp>,
    zoom_in: bool,
) -> impl IntoElement {
    let mut button = div()
        .id(id)
        .w(px(20.))
        .h(px(20.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .text_color(rgb(if enabled { INK } else { DISABLED }))
        .aria_label(label)
        .child(mark);
    if enabled {
        button = button
            .hover(|style| style.bg(rgb(HOVER)))
            .on_click(move |_, window, cx| {
                entity.update(cx, |this, cx| {
                    this.nudge_zoom(
                        if zoom_in {
                            ZOOM_STEP as i16
                        } else {
                            -(ZOOM_STEP as i16)
                        },
                        window,
                        cx,
                    );
                });
                window.refresh();
            });
    }
    button
}

#[derive(Clone, Copy)]
enum UnsavedChoice {
    Save,
    Discard,
    Cancel,
}

fn unsaved_button(
    id: &'static str,
    label: &'static str,
    choice: UnsavedChoice,
    entity: Entity<SpreadsheetApp>,
) -> impl IntoElement {
    let primary = matches!(choice, UnsavedChoice::Save);
    div()
        .id(id)
        .h(px(28.))
        .px(px(12.))
        .flex()
        .items_center()
        .rounded(px(4.))
        .bg(rgb(if primary { GREEN } else { CANVAS }))
        .text_color(rgb(if primary { WHITE } else { INK }))
        .hover(|style| style.bg(rgb(if primary { GREEN_DARK } else { HOVER })))
        .child(label)
        .on_click(move |_, window, cx| {
            entity.update(cx, |this, cx| match choice {
                UnsavedChoice::Save => this.save_then_continue(window, cx),
                UnsavedChoice::Discard => this.discard_unsaved(window, cx),
                UnsavedChoice::Cancel => this.cancel_unsaved(window, cx),
            });
            window.refresh();
        })
}

fn dialog_button(
    id: &'static str,
    label: &'static str,
    confirm: bool,
    entity: Entity<SpreadsheetApp>,
) -> impl IntoElement {
    div()
        .id(id)
        .h(px(28.))
        .px(px(12.))
        .flex()
        .items_center()
        .rounded(px(4.))
        .bg(rgb(if confirm { GREEN } else { CANVAS }))
        .text_color(rgb(if confirm { WHITE } else { INK }))
        .hover(|style| style.bg(rgb(if confirm { GREEN_DARK } else { HOVER })))
        .child(label)
        .on_click(move |_, window, cx| {
            entity.update(cx, |this, cx| {
                if confirm {
                    this.finish_delete(window, cx);
                } else {
                    this.confirm_delete = None;
                    this.focus_grid = true;
                    cx.notify();
                }
            });
            window.refresh();
        })
}

#[derive(Clone, Copy)]
struct RangeEdges {
    top: bool,
    bottom: bool,
    left: bool,
    right: bool,
}

fn range_is_single_cell(edges: RangeEdges) -> bool {
    edges.top && edges.bottom && edges.left && edges.right
}

fn overflow_overlay(
    x: f32,
    width: f32,
    height: f32,
    font: f32,
    pad: f32,
    cell: Cell,
    cut: bool,
) -> impl IntoElement {
    let mut text = div()
        .overflow_hidden()
        .whitespace_nowrap()
        .child(cell.text.clone());
    if cell.underline && !cell.text.is_empty() {
        text = text.underline();
    }
    let mut view = div()
        .absolute()
        .left(px(x))
        .top(px(0.))
        .w(px(width))
        .h(px(height))
        .flex()
        .items_center()
        .overflow_hidden()
        .px(px(pad))
        .text_color(rgb(if cut { MUTED } else { INK }))
        .text_size(px(font))
        .child(text);
    if cell.bold {
        view = view.font_weight(FontWeight::BOLD);
    }
    if cell.italic {
        view = view.italic();
    }
    view
}

fn data_cell(
    sheet: usize,
    col: usize,
    row: usize,
    cell: Cell,
    active: bool,
    in_range: bool,
    edges: RangeEdges,
    cut: bool,
    edit_in_cell: bool,
    hide_text: bool,
    gridlines: bool,
    width: f32,
    height: f32,
    font: f32,
    pad: f32,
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
        .w(px(width))
        .h(px(height))
        .flex_shrink_0()
        .flex()
        .items_center()
        .overflow_hidden()
        .px(px(pad))
        .bg(rgb(if active {
            SELECTED
        } else if in_range {
            RANGE
        } else {
            WHITE
        }))
        .text_color(rgb(if cut { MUTED } else { INK }))
        .text_size(px(font))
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
        view = view.child(Input::new(&formula).small().appearance(false).w_full());
    } else if !hide_text {
        view = view.child(text);
    }

    if in_range && !range_is_single_cell(edges) {
        let mut outline = div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .border_color(rgb(GREEN));
        if edges.top {
            outline = outline.border_t_1();
        }
        if edges.bottom {
            outline = outline.border_b_1();
        }
        if edges.left {
            outline = outline.border_l_1();
        }
        if edges.right {
            outline = outline.border_r_1();
        }
        view = view.child(outline);
    }

    if active || cut {
        let mut ring = div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .border_1()
            .border_color(rgb(if cut { CUT } else { GREEN }));
        if cut {
            ring = ring.border_dashed();
        }
        view = view.child(ring);
    }

    view.on_mouse_down(
        MouseButton::Left,
        move |event: &MouseDownEvent, window, cx| {
            entity.update(cx, |this, cx| {
                this.begin_range_drag(col, row, event.modifiers.shift, window, cx);
            });
            window.refresh();
        },
    )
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
        assert_eq!(
            parse_cell_address("XFD1048576"),
            Some((SHEET_COLUMNS - 1, SHEET_ROWS - 1))
        );
        assert_eq!(parse_cell_address("A0"), None);
        assert_eq!(parse_cell_address("XFE1"), None);
        assert_eq!(parse_cell_address("1A"), None);
        assert_eq!(parse_cell_address(""), None);
        assert_eq!(parse_selection("B2:D4"), Some((1, 1, 3, 3)));
        assert_eq!(parse_selection("C3"), Some((2, 2, 2, 2)));
        assert_eq!(parse_selection("A1:"), None);
    }

    #[test]
    fn selection_range_covers_both_corners() {
        let range = CellRange::new(3, 4, 1, 2);
        assert!(range.contains(1, 2));
        assert!(range.contains(3, 4));
        assert!(range.contains(2, 3));
        assert!(!range.contains(0, 2));
        assert!(!range.is_single());
        assert_eq!(range.label(1, 2), "B3:D5");
        assert_eq!(CellRange::new(0, 0, 0, 0).label(0, 0), "A1");
    }

    #[test]
    fn sheet_content_ignores_blank_cells() {
        let mut sheet = Sheet::new(1, 1);
        assert!(!sheet.has_content());
        sheet.cells.insert((0, 0), Cell::default());
        assert!(!sheet.has_content());
        sheet.cells.get_mut(&(0, 0)).unwrap().text = "Hi".into();
        assert!(sheet.has_content());
    }

    #[test]
    fn column_names_match_excel() {
        assert_eq!(column_name(0), "A");
        assert_eq!(column_name(25), "Z");
        assert_eq!(column_name(26), "AA");
        assert_eq!(column_name(SHEET_COLUMNS - 1), "XFD");
        assert_eq!(cell_address(0, 0), "A1");
        assert_eq!(cell_address(26, 9), "AA10");
        assert_eq!(
            cell_address(SHEET_COLUMNS - 1, SHEET_ROWS - 1),
            "XFD1048576"
        );
    }

    fn default_axes() -> (SizeAxis, SizeAxis) {
        (default_cols(), default_rows())
    }

    #[test]
    fn scrolling_reveals_later_cells() {
        let (cols, rows) = default_axes();
        let origin = visible_window(
            0.,
            0.,
            CELL_WIDTH as f64 * 10.,
            CELL_HEIGHT as f64 * 20.,
            &cols,
            &rows,
        );
        assert_eq!(origin.col_start, 0);
        assert_eq!(origin.row_start, 0);
        assert_eq!(origin.col_slip, 0.);
        assert_eq!(origin.row_slip, 0.);

        let shifted = visible_window(
            (CELL_WIDTH + 12.) as f64,
            (CELL_HEIGHT * 3. + 4.) as f64,
            800.,
            400.,
            &cols,
            &rows,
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
        let (cols, rows) = default_axes();
        let mut previous = visible_window(0., 0., view_w, view_h, &cols, &rows);
        for step in 1..80 {
            let next = visible_window(step as f64, step as f64, view_w, view_h, &cols, &rows);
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
        let (cols, rows) = default_axes();
        let almost = visible_window(max_x - 1., max_y - 1., view_w, view_h, &cols, &rows);
        let end = visible_window(f64::MAX, f64::MAX, view_w, view_h, &cols, &rows);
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
        let rows = default_rows();
        let cols = default_cols();
        let top = scroll_extent(0., viewport, &rows, SHEET_ROWS);
        let lower = scroll_extent(400. * CELL_HEIGHT as f64, viewport, &rows, SHEET_ROWS);
        assert!(lower > top);
        assert!((top / viewport - SCROLL_MIN_PAGES).abs() < 0.01);
        assert_eq!(scroll_extent(0., viewport, &rows, SHEET_ROWS), top);
        let end_y = SHEET_ROWS as f64 * CELL_HEIGHT as f64 - viewport;
        assert_eq!(
            scroll_extent(end_y, viewport, &rows, SHEET_ROWS),
            SHEET_ROWS as f64 * CELL_HEIGHT as f64
        );

        let view_w = CELL_WIDTH as f64 * 10.;
        let left = scroll_extent(0., view_w, &cols, SHEET_COLUMNS);
        let right = scroll_extent(200. * CELL_WIDTH as f64, view_w, &cols, SHEET_COLUMNS);
        assert!(right > left);
        assert!((left / view_w - SCROLL_MIN_PAGES).abs() < 0.01);
        let end_x = SHEET_COLUMNS as f64 * CELL_WIDTH as f64 - view_w;
        assert_eq!(
            scroll_extent(end_x, view_w, &cols, SHEET_COLUMNS),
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
        let mut sheets = vec![Sheet::new(1, 1), Sheet::new(2, 2)];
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

    #[test]
    fn custom_sizes_shift_the_visible_window() {
        let mut cols = default_cols();
        cols.overrides.insert(0, 160.);
        let mut rows = default_rows();
        rows.overrides.insert(1, 40.);
        assert!((cols.offset(1) - 160.).abs() < 0.01);
        assert!((rows.offset(2) - (CELL_HEIGHT + 40.) as f64).abs() < 0.01);
        let (col, slip) = cols.index_at(170., SHEET_COLUMNS);
        assert_eq!(col, 1);
        assert!((slip - 10.).abs() < 0.01);
        let window = visible_window(170., 30., 400., 200., &cols, &rows);
        assert_eq!(window.col_start, 1);
        assert_eq!(window.col_slip, 10.);
        assert_eq!(window.row_start, 1);
        assert_eq!(window.row_slip, 8.);
    }

    #[test]
    fn fill_repeats_the_source_block() {
        let source = CellRange::new(0, 0, 1, 0);
        let dest = source.union_point(1, 2);
        let mut cells = HashMap::new();
        cells.insert(
            (0, 0),
            Cell {
                text: "A".into(),
                ..Cell::default()
            },
        );
        cells.insert(
            (1, 0),
            Cell {
                text: "B".into(),
                ..Cell::default()
            },
        );
        let writes = fill_copies(source, dest, &cells);
        assert_eq!(writes.len(), 4);
        assert_eq!(
            writes
                .iter()
                .find(|((col, row), _)| *col == 0 && *row == 1)
                .unwrap()
                .1
                .text,
            "A"
        );
        assert_eq!(
            writes
                .iter()
                .find(|((col, row), _)| *col == 1 && *row == 2)
                .unwrap()
                .1
                .text,
            "B"
        );
        assert!(
            writes
                .iter()
                .all(|((col, row), _)| !source.contains(*col, *row))
        );
    }

    #[test]
    fn zoom_stays_inside_the_range() {
        assert_eq!(clamp_zoom(10), ZOOM_MIN);
        assert_eq!(clamp_zoom(100), 100);
        assert_eq!(clamp_zoom(900), ZOOM_MAX);
        assert!((zoom_scale(50) - 0.5).abs() < f32::EPSILON);
        let scaled = default_cols().scaled(2.);
        assert!((scaled.size(0) - CELL_WIDTH * 2.).abs() < 0.01);
    }

    #[test]
    fn tsv_round_trips_tabs_quotes_and_newlines() {
        let rows = vec![
            vec![
                Cell {
                    text: "Alpha".into(),
                    ..Cell::default()
                },
                Cell {
                    text: "B\travo".into(),
                    bold: true,
                    ..Cell::default()
                },
            ],
            vec![
                Cell {
                    text: "say \"hi\"".into(),
                    italic: true,
                    ..Cell::default()
                },
                Cell {
                    text: "line\nbreak".into(),
                    ..Cell::default()
                },
            ],
        ];
        let tsv = cells_to_tsv(&rows);
        assert_eq!(
            tsv,
            "Alpha\t\"B\travo\"\n\"say \"\"hi\"\"\"\t\"line\nbreak\""
        );
        assert_eq!(
            parse_tsv(&tsv),
            vec![
                vec!["Alpha".to_string(), "B\travo".to_string()],
                vec!["say \"hi\"".to_string(), "line\nbreak".to_string()],
            ]
        );
        assert!(clipboard_text_matches(&format!("{tsv}\n"), &tsv));
        assert!(clipboard_text_matches(&tsv.replace('\n', "\r\n"), &tsv));
        assert!(!clipboard_text_matches("from another app", &tsv));
    }

    #[test]
    fn paste_plain_text_splits_on_tabs_and_lines() {
        assert_eq!(
            parse_tsv("one\ttwo\nthree"),
            vec![
                vec!["one".to_string(), "two".to_string()],
                vec!["three".to_string()],
            ]
        );
        assert_eq!(parse_tsv("solo"), vec![vec!["solo".to_string()]]);
        assert_eq!(parse_tsv(""), vec![vec![String::new()]]);
    }

    #[test]
    fn long_text_spills_until_a_filled_neighbor() {
        let mut cells = HashMap::new();
        cells.insert(
            (0, 0),
            Cell {
                text: "A very long heading".into(),
                ..Cell::default()
            },
        );
        assert_eq!(overflow_last_col(&cells, 0, 0, 8), 8);
        cells.insert(
            (2, 0),
            Cell {
                text: "Stop".into(),
                ..Cell::default()
            },
        );
        assert_eq!(overflow_last_col(&cells, 0, 0, 8), 1);
        cells.insert(
            (0, 1),
            Cell {
                text: "Right aligned heading".into(),
                align: Align::Right,
                ..Cell::default()
            },
        );
        assert_eq!(overflow_last_col(&cells, 0, 1, 8), 0);
        assert_eq!(overflow_origin_left_of(&cells, 1, 0, 8), Some(0));
        cells.insert(
            (3, 0),
            Cell {
                text: "Block".into(),
                ..Cell::default()
            },
        );
        assert_eq!(overflow_origin_left_of(&cells, 3, 0, 8), None);
    }

    #[test]
    fn sheet_keeps_resized_columns_and_rows() {
        let mut sheet = Sheet::new(1, 1);
        sheet.set_col_width(2, 180.);
        sheet.set_row_height(4, 48.);
        assert_eq!(sheet.col_width(2), 180.);
        assert_eq!(sheet.row_height(4), 48.);
        sheet.set_col_width(2, CELL_WIDTH);
        sheet.set_row_height(4, CELL_HEIGHT);
        assert!(sheet.col_widths.is_empty());
        assert!(sheet.row_heights.is_empty());
        sheet.set_col_width(0, 4.);
        sheet.set_row_height(0, 900.);
        assert_eq!(sheet.col_width(0), MIN_COL_WIDTH);
        assert_eq!(sheet.row_height(0), MAX_ROW_HEIGHT);
    }
}
