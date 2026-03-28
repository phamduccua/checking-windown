const { app, BrowserWindow, ipcMain, session } = require("electron");
const path = require("path");
const activeWin = require("active-win");

let mainWindow;
let subject = null;
let shrinkSent = false;
let allowClose = false;

let currentUsername = null;
let currentAppToken = null;

function createWindow() {
  mainWindow = new BrowserWindow({
    width: 1000,
    height: 800,
    autoHideMenuBar: true,
    kiosk: true,
    frame: false,
    webPreferences: {
      preload: path.join(__dirname, "preload.js"),
      nodeIntegration: false,
      contextIsolation: true,
      webviewTag: true
    }
  });

  mainWindow.webContents.on("did-attach-webview", (event, wc) => {
    wc.on("before-input-event", (event, input) => {
      if (input.key === "F11") {
        event.preventDefault();
      }
    });
  });

  mainWindow.loadFile("index.html");

  mainWindow.on("enter-full-screen", () => {
    shrinkSent = false;
    mainWindow.webContents.send("fullscreen-changed", true);
  });

  mainWindow.on("leave-full-screen", () => {
    mainWindow.webContents.send("fullscreen-changed", false);
    checkWindowState();
  });

  mainWindow.on("maximize", () => {
    shrinkSent = false;
    mainWindow.webContents.send("maximize-changed", true);
  });

  mainWindow.on("unmaximize", () => {
    mainWindow.webContents.send("maximize-changed", false);
    checkWindowState();
  });

  mainWindow.on("resize", () => {
    checkWindowState();
  });

  mainWindow.on("close", (event) => {
    if (allowClose) return;
    if (!subject) return;

    event.preventDefault();
    mainWindow.webContents.send("clicked-x", { subject });
  });
}

function checkWindowState() {
  if (!mainWindow || !subject) return;
  if (shrinkSent) return;

  const isFullscreen = mainWindow.isFullScreen();
  const isMaximized = mainWindow.isMaximized();

  if (!isFullscreen && !isMaximized) {
    shrinkSent = true;
    mainWindow.webContents.send("window-shrinked", { subject });
  }
}

app.whenReady().then(async () => {
  const defaultSession = session.defaultSession;
  const webviewSession = session.fromPartition("persist:exam");

  await defaultSession.clearStorageData({
    storages: ["cookies", "localstorage", "sessionstorage"]
  });

  await webviewSession.clearStorageData({
    storages: ["cookies", "localstorage", "sessionstorage"]
  });

  webviewSession.webRequest.onBeforeSendHeaders((details, callback) => {
    if (currentAppToken) {
      details.requestHeaders["X-App-Token"] = currentAppToken;
    }

    if (currentUsername) {
      details.requestHeaders["username"] = currentUsername;
    }

    callback({ requestHeaders: details.requestHeaders });
  });

  createWindow();
});

app.on("window-all-closed", () => {
  if (process.platform !== "darwin") app.quit();
});

app.on("activate", () => {
  if (BrowserWindow.getAllWindows().length === 0) createWindow();
});

ipcMain.handle("get-active-window", async () => {
  return await activeWin();
});

ipcMain.on("set-fullscreen", (_, value) => {
  if (mainWindow) mainWindow.setFullScreen(value);
});

ipcMain.on("set-maximize", (_, value) => {
  if (!mainWindow) return;
  value ? mainWindow.maximize() : mainWindow.unmaximize();
});

ipcMain.on("set-subject", (_, value) => {
  subject = value;
  shrinkSent = false;
});

ipcMain.on("allow-close", () => {
  allowClose = true;
  app.quit();
});

ipcMain.on("set-auth-info", (_, payload) => {
  currentUsername = payload?.username || null;
  currentAppToken = payload?.appToken || null;
});