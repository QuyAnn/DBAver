// SPDX-License-Identifier: Apache-2.0

import desktopConfig from '../../src-tauri/tauri.conf.json';

// A fork must not replace itself with an upstream bundle.
export const APP_UPDATES_ENABLED = desktopConfig.plugins.updater.endpoints.length > 0;
