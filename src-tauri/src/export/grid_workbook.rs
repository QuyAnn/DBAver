// SPDX-License-Identifier: Apache-2.0

use rust_xlsxwriter::Workbook;

const MAX_CELLS: usize = 100_000;
const MAX_TEXT_BYTES: usize = 4 * 1024 * 1024;
const MAX_COLUMNS: usize = 16_384;
const MAX_CELL_UTF16: usize = 32_767;

pub(crate) fn encode(
    columns: Vec<String>,
    rows: Vec<Vec<Option<String>>>,
) -> Result<Vec<u8>, String> {
    if columns.is_empty() || columns.len() > MAX_COLUMNS {
        return Err("The grid has an invalid number of columns for Excel.".into());
    }
    if rows.len().saturating_add(1).saturating_mul(columns.len()) > MAX_CELLS {
        return Err("Too many cells for Excel export. Select fewer rows and try again.".into());
    }
    let mut text_bytes = 0usize;
    for text in columns
        .iter()
        .chain(rows.iter().flat_map(|row| row.iter().flatten()))
    {
        text_bytes = text_bytes.saturating_add(text.len());
        if text_bytes > MAX_TEXT_BYTES {
            return Err("Too much text for Excel export. Select fewer rows and try again.".into());
        }
        if text.encode_utf16().count() > MAX_CELL_UTF16 {
            return Err("A cell exceeds Excel's text limit. Export it as CSV or JSON.".into());
        }
    }
    if rows.iter().any(|row| row.len() != columns.len()) {
        return Err("The grid data does not match its columns.".into());
    }

    let mut workbook = Workbook::new();
    let sheet = workbook.add_worksheet();
    let workbook_error = |_| "Could not generate the Excel workbook.".to_string();
    for (column, header) in columns.into_iter().enumerate() {
        sheet
            .write_string(0, column as u16, header)
            .map_err(workbook_error)?;
    }
    for (row, values) in rows.into_iter().enumerate() {
        for (column, text) in values.into_iter().enumerate() {
            if let Some(text) = text {
                // Write literal strings, including leading "=" and long Oracle numbers.
                sheet
                    .write_string((row + 1) as u32, column as u16, text)
                    .map_err(workbook_error)?;
            }
        }
    }
    workbook.save_to_buffer().map_err(workbook_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Read};

    #[test]
    fn preserves_unicode_exact_numbers_and_formula_like_text_without_formula_elements() {
        let workbook = encode(
            vec!["Mã khách hàng".to_string(), "Biểu thức".to_string()],
            vec![vec![
                Some("0000123456789123456789".to_string()),
                Some("=1+1".to_string()),
            ]],
        )
        .unwrap();
        let mut zip = zip::ZipArchive::new(Cursor::new(workbook)).unwrap();
        let mut strings = String::new();
        zip.by_name("xl/sharedStrings.xml")
            .unwrap()
            .read_to_string(&mut strings)
            .unwrap();
        assert!(strings.contains("Mã khách hàng"));
        assert!(strings.contains("0000123456789123456789"));
        assert!(strings.contains("=1+1"));

        let mut sheet = String::new();
        zip.by_name("xl/worksheets/sheet1.xml")
            .unwrap()
            .read_to_string(&mut sheet)
            .unwrap();
        assert!(sheet.contains(r#"r="A2" t="s""#));
        assert!(sheet.contains(r#"r="B2" t="s""#));
        assert!(!sheet.contains("<f>"));
    }

    #[test]
    fn rejects_oversize_and_malformed_cells_instead_of_truncating_them() {
        assert!(encode(vec!["C".to_string()], vec![vec![]]).is_err());
        let oversize = "😃".repeat(MAX_CELL_UTF16 / 2 + 1);
        assert!(encode(vec!["C".to_string()], vec![vec![Some(oversize)]]).is_err());
        assert!(
            encode(vec!["C".to_string()], vec![vec![None]; MAX_CELLS])
                .unwrap_err()
                .contains("Too many cells")
        );
    }
}
