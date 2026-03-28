const { contextBridge, ipcRenderer } = require("electron");

contextBridge.exposeInMainWorld("api", {
  setFullscreen: (value) => ipcRenderer.send("set-fullscreen", value),
  setMaximize: (value) => ipcRenderer.send("set-maximize", value),
  setSubject: (subject) => ipcRenderer.send("set-subject", subject),

  getActiveWindow: () => ipcRenderer.invoke("get-active-window"),
  allowClose: () => ipcRenderer.send("allow-close"),

  setAuthInfo: (authInfo) => ipcRenderer.send("set-auth-info", authInfo),

  onFullscreenChange: (cb) =>
    ipcRenderer.on("fullscreen-changed", (_, v) => cb(v)),

  onMaximizeChange: (cb) =>
    ipcRenderer.on("maximize-changed", (_, v) => cb(v)),

  onWindowShrinked: (cb) =>
    ipcRenderer.on("window-shrinked", (_, data) => cb(data)),

  onClickedX: (cb) =>
    ipcRenderer.on("clicked-x", (_, data) => cb(data))
});
