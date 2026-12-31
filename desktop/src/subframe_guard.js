// Appended to Tauri's IPC setup, which runs before the scripts that install
// `invoke`, callbacks and the global API. WebView2 runs every initialization
// script in every frame (wry ignores main-frame-only there), so an untrusted
// subframe (or an isolated top-level `mailx-body` print window) would otherwise
// get the IPC bridge. Freezing the internals makes those later scripts fail in
// subframes and isolated body origins while keeping trusted app windows intact.
;(function () {
  var loc = window.location
  var isBodyOrigin = Boolean(
    loc && (loc.protocol === 'mailx-body:' || loc.hostname === 'mailx-body.localhost'),
  )
  if (window.top === window && !isBodyOrigin) return
  for (const name of ['__TAURI__', '__TAURI_IIFE__']) {
    Object.defineProperty(window, name, { value: undefined })
  }
  const internals = window.__TAURI_INTERNALS__
  if (internals) {
    // Remove every callable bridge member before freezing. WebView2 may run
    // this init script after some Tauri scripts already captured references,
    // but a subframe must not retain a callable postMessage/invoke on the
    // window object or inside the plugins map.
    try {
      for (const key of Object.keys(internals)) {
        try {
          delete internals[key]
        } catch (_) {}
        try {
          if (key in internals) internals[key] = undefined
        } catch (_) {}
      }
    } catch (_) {}
    try {
      if (internals.plugins && typeof internals.plugins === 'object') {
        for (const key of Object.keys(internals.plugins)) {
          try {
            delete internals.plugins[key]
          } catch (_) {}
          try {
            if (key in internals.plugins) internals.plugins[key] = undefined
          } catch (_) {}
        }
        Object.freeze(internals.plugins)
      }
    } catch (_) {}
    try {
      Object.freeze(internals)
    } catch (_) {}
  }
  try {
    delete window.ipc
  } catch (_) {}
  try {
    if (window.ipc !== undefined) window.ipc = undefined
  } catch (_) {}
})()
