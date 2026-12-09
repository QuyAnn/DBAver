// SPDX-License-Identifier: Apache-2.0

use tauri::ipc::Response;

use crate::export::grid_workbook::encode;

#[tauri::command]
pub async fn encode_grid_workbook(
    columns: Vec<String>,
    rows: Vec<Vec<Option<String>>>,
) -> Result<Response, String> {
    tauri::async_runtime::spawn_blocking(move || encode(columns, rows).map(Response::new))
        .await
        .map_err(|_| "Could not generate the Excel workbook.".to_string())?
}
