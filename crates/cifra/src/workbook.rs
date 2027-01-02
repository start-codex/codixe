//! The workbook file Cifra reads and writes.
//! Formulas stay as the text the user typed. Nothing here evaluates them.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{
    Align, Cell, MAX_COL_WIDTH, MAX_ROW_HEIGHT, MIN_COL_WIDTH, MIN_ROW_HEIGHT, SHEET_COLUMNS,
    SHEET_ROWS, Sheet,
};

const FORMAT: &str = "cifra-workbook";
const VERSION: u32 = 1;
pub const EXTENSION: &str = "cifra";

#[derive(Serialize, Deserialize)]
struct FileWorkbook {
    format: String,
    version: u32,
    #[serde(default)]
    active_sheet: usize,
    sheets: Vec<FileSheet>,
}

#[derive(Serialize, Deserialize)]
struct FileSheet {
    #[serde(default)]
    name: String,
    number: usize,
    #[serde(default)]
    cells: Vec<FileCell>,
    #[serde(default)]
    column_widths: Vec<FileSize>,
    #[serde(default)]
    row_heights: Vec<FileSize>,
}

#[derive(Serialize, Deserialize)]
struct FileCell {
    column: usize,
    row: usize,
    #[serde(default)]
    text: String,
    #[serde(default)]
    bold: bool,
    #[serde(default)]
    italic: bool,
    #[serde(default)]
    underline: bool,
    #[serde(default)]
    align: FileAlign,
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum FileAlign {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Serialize, Deserialize)]
struct FileSize {
    index: usize,
    size: f32,
}

pub struct LoadedWorkbook {
    pub sheets: Vec<Sheet>,
    pub active_sheet: usize,
    pub next_sheet_number: usize,
    pub next_sheet_id: usize,
}

pub fn encode(sheets: &[Sheet], active_sheet: usize) -> Result<String, String> {
    if sheets.is_empty() {
        return Err("workbook has no sheets".into());
    }
    let file = FileWorkbook {
        format: FORMAT.into(),
        version: VERSION,
        active_sheet: active_sheet.min(sheets.len() - 1),
        sheets: sheets.iter().map(sheet_to_file).collect(),
    };
    serde_json::to_string_pretty(&file).map_err(|error| error.to_string())
}

pub fn decode(text: &str) -> Result<LoadedWorkbook, String> {
    let file: FileWorkbook = serde_json::from_str(text).map_err(|error| error.to_string())?;
    if file.format != FORMAT {
        return Err("not a Cifra workbook".into());
    }
    if file.version != VERSION {
        return Err(format!("unsupported workbook version {}", file.version));
    }
    if file.sheets.is_empty() {
        return Err("workbook has no sheets".into());
    }
    let mut sheets = Vec::with_capacity(file.sheets.len());
    let mut next_number = 1usize;
    for (index, sheet) in file.sheets.into_iter().enumerate() {
        let loaded = sheet_from_file(index + 1, sheet)?;
        next_number = next_number.max(loaded.number.saturating_add(1));
        sheets.push(loaded);
    }
    let active_sheet = file.active_sheet.min(sheets.len() - 1);
    let next_sheet_id = sheets.len() + 1;
    Ok(LoadedWorkbook {
        sheets,
        active_sheet,
        next_sheet_number: next_number,
        next_sheet_id,
    })
}

pub fn save(path: &Path, sheets: &[Sheet], active_sheet: usize) -> io::Result<()> {
    let text = encode(sheets, active_sheet).map_err(io::Error::other)?;
    let temporary = temporary_path(path);
    fs::write(&temporary, text)?;
    fs::rename(&temporary, path).or_else(|error| {
        let _ = fs::remove_file(&temporary);
        Err(error)
    })
}

pub fn load(path: &Path) -> Result<LoadedWorkbook, String> {
    let text = fs::read_to_string(path).map_err(|error| error.to_string())?;
    decode(&text)
}

pub fn with_extension(path: PathBuf) -> PathBuf {
    if path.extension().is_some() {
        path
    } else {
        path.with_extension(EXTENSION)
    }
}

fn temporary_path(path: &Path) -> PathBuf {
    let mut temporary = path.as_os_str().to_os_string();
    temporary.push(".tmp");
    PathBuf::from(temporary)
}

fn sheet_to_file(sheet: &Sheet) -> FileSheet {
    let mut cells: Vec<FileCell> = sheet
        .cells
        .iter()
        .filter(|(_, cell)| !cell.is_blank())
        .map(|(&(column, row), cell)| FileCell {
            column,
            row,
            text: cell.text.clone(),
            bold: cell.bold,
            italic: cell.italic,
            underline: cell.underline,
            align: align_to_file(cell.align),
        })
        .collect();
    cells.sort_by_key(|cell| (cell.row, cell.column));
    FileSheet {
        name: sheet.name.clone(),
        number: sheet.number,
        cells,
        column_widths: sizes_to_file(&sheet.col_widths),
        row_heights: sizes_to_file(&sheet.row_heights),
    }
}

fn sheet_from_file(id: usize, file: FileSheet) -> Result<Sheet, String> {
    if file.number == 0 {
        return Err("sheet number must be at least 1".into());
    }
    let mut sheet = Sheet::new(id, file.number);
    sheet.name = file.name;
    for cell in file.cells {
        if cell.column >= SHEET_COLUMNS || cell.row >= SHEET_ROWS {
            return Err("cell is outside the sheet".into());
        }
        let stored = Cell {
            text: cell.text,
            bold: cell.bold,
            italic: cell.italic,
            underline: cell.underline,
            align: align_from_file(cell.align),
        };
        if !stored.is_blank() {
            sheet.cells.insert((cell.column, cell.row), stored);
        }
    }
    sheet.col_widths = sizes_from_file(
        file.column_widths,
        SHEET_COLUMNS,
        MIN_COL_WIDTH,
        MAX_COL_WIDTH,
    )?;
    sheet.row_heights =
        sizes_from_file(file.row_heights, SHEET_ROWS, MIN_ROW_HEIGHT, MAX_ROW_HEIGHT)?;
    Ok(sheet)
}

fn sizes_to_file(sizes: &HashMap<usize, f32>) -> Vec<FileSize> {
    let mut items: Vec<FileSize> = sizes
        .iter()
        .map(|(&index, &size)| FileSize { index, size })
        .collect();
    items.sort_by_key(|item| item.index);
    items
}

fn sizes_from_file(
    items: Vec<FileSize>,
    limit: usize,
    min: f32,
    max: f32,
) -> Result<HashMap<usize, f32>, String> {
    let mut sizes = HashMap::new();
    for item in items {
        if item.index >= limit {
            return Err("size is outside the sheet".into());
        }
        if !item.size.is_finite() {
            return Err("size is not a number".into());
        }
        sizes.insert(item.index, item.size.clamp(min, max));
    }
    Ok(sizes)
}

fn align_to_file(align: Align) -> FileAlign {
    match align {
        Align::Left => FileAlign::Left,
        Align::Center => FileAlign::Center,
        Align::Right => FileAlign::Right,
    }
}

fn align_from_file(align: FileAlign) -> Align {
    match align {
        FileAlign::Left => Align::Left,
        FileAlign::Center => Align::Center,
        FileAlign::Right => Align::Right,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CELL_HEIGHT, CELL_WIDTH};

    fn sample() -> Vec<Sheet> {
        let mut sheet = Sheet::new(1, 1);
        sheet.name = "Sales".into();
        sheet.cells.insert(
            (0, 0),
            Cell {
                text: "=1+1".into(),
                bold: true,
                italic: true,
                underline: true,
                align: Align::Center,
            },
        );
        sheet.cells.insert(
            (2, 3),
            Cell {
                text: "hola".into(),
                align: Align::Right,
                ..Cell::default()
            },
        );
        sheet.set_col_width(2, 180.);
        sheet.set_row_height(4, 48.);
        let mut second = Sheet::new(2, 2);
        second.cells.insert(
            (1, 1),
            Cell {
                text: "plain".into(),
                ..Cell::default()
            },
        );
        vec![sheet, second]
    }

    #[test]
    fn workbook_round_trip_keeps_content_and_sizes() {
        let sheets = sample();
        let text = encode(&sheets, 1).unwrap();
        let loaded = decode(&text).unwrap();
        assert_eq!(loaded.active_sheet, 1);
        assert_eq!(loaded.sheets.len(), 2);
        assert_eq!(loaded.sheets[0].name, "Sales");
        assert_eq!(loaded.sheets[0].number, 1);
        let cell = loaded.sheets[0].cells.get(&(0, 0)).unwrap();
        assert_eq!(cell.text, "=1+1");
        assert!(cell.bold && cell.italic && cell.underline);
        assert_eq!(cell.align, Align::Center);
        assert_eq!(loaded.sheets[0].cells.get(&(2, 3)).unwrap().text, "hola");
        assert_eq!(loaded.sheets[0].col_width(2), 180.);
        assert_eq!(loaded.sheets[0].row_height(4), 48.);
        assert_eq!(loaded.sheets[0].col_width(0), CELL_WIDTH);
        assert_eq!(loaded.sheets[0].row_height(0), CELL_HEIGHT);
        assert_eq!(loaded.sheets[1].cells.get(&(1, 1)).unwrap().text, "plain");
        assert_eq!(loaded.next_sheet_number, 3);
    }

    #[test]
    fn blank_cells_are_omitted() {
        let mut sheet = Sheet::new(1, 1);
        sheet.cells.insert((0, 0), Cell::default());
        let text = encode(&[sheet], 0).unwrap();
        assert!(!text.contains("\"column\""));
        let loaded = decode(&text).unwrap();
        assert!(loaded.sheets[0].cells.is_empty());
    }

    #[test]
    fn rejects_other_files() {
        assert!(decode("{\"format\":\"other\",\"version\":1,\"sheets\":[]}").is_err());
        assert!(decode("not json").is_err());
        assert!(
            decode("{\"format\":\"cifra-workbook\",\"version\":2,\"sheets\":[{\"number\":1}]}")
                .is_err()
        );
        assert!(decode("{\"format\":\"cifra-workbook\",\"version\":1,\"sheets\":[]}").is_err());
    }

    #[test]
    fn save_and_load_use_the_file() {
        let directory = std::env::temp_dir();
        let path = directory.join(format!("cifra-workbook-test-{}.cifra", std::process::id()));
        save(&path, &sample(), 0).unwrap();
        let loaded = load(&path).unwrap();
        let _ = fs::remove_file(&path);
        assert_eq!(loaded.sheets[0].name, "Sales");
        assert_eq!(loaded.sheets[0].cells.get(&(0, 0)).unwrap().text, "=1+1");
    }

    #[test]
    fn missing_extension_becomes_cifra() {
        assert_eq!(
            with_extension(PathBuf::from("Book1")),
            PathBuf::from("Book1.cifra")
        );
        assert_eq!(
            with_extension(PathBuf::from("Book1.cifra")),
            PathBuf::from("Book1.cifra")
        );
    }
}
