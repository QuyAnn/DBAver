// SPDX-License-Identifier: Apache-2.0

import { invoke } from '@tauri-apps/api/core';

/** Desktop file publication, authorized by the existing filesystem/dialog scope. */
export async function writeTextFileAtomic(path: string, contents: string): Promise<void> {
  await invoke<void>('write_text_file_atomic', { path, contents });
}

/** Encode already-loaded grid values without executing SQL or choosing a file path. */
export async function encodeGridWorkbook(
  columns: string[],
  rows: (string | null)[][]
): Promise<Uint8Array> {
  const bytes = await invoke<ArrayBuffer>('encode_grid_workbook', { columns, rows });
  return new Uint8Array(bytes);
}
