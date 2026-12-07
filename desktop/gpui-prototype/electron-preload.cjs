const { contextBridge } = require("electron");

// Use the desktop renderer path with a read-only bridge for this benchmark.
contextBridge.exposeInMainWorld("desktop", {
  platform: process.platform,
  onAccountConnected: () => () => {},
  onMailChanged: () => () => {},
  onWindowState: () => () => {},
});
