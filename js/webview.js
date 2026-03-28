const buttons = document.querySelectorAll(".list-container button");
const listContainer = document.querySelector(".list-container");
const webContainer = document.getElementById("webContainer");
const webview = document.getElementById("myWeb");
const reloadBtn = document.getElementById("reloadBtn"); // Lấy nút reload
const originalTitle = document.title;

if (reloadBtn) {
  reloadBtn.addEventListener("click", () => {
    if (webview) {
      webview.reload();
    }
  });
}

let lastApp = null;
let lastTitle = null;
let shrinkLogged = false;

let justEnteredSubject = false;

/* ===== CHỌN MÔN ===== */
buttons.forEach(btn => {
  btn.addEventListener("click", () => {
    const url = btn.dataset.url;

    const label = btn.dataset.label || btn.querySelector('.btn-text')?.textContent?.trim() || btn.textContent.trim();

    webview.src = url;

    listContainer.style.display = "none";
    webContainer.classList.add("active");

    document.title = `${originalTitle} - ${label}`;

    let subject = null;
    let fullscreen = false;
    let maximize = false;

    if (url.includes("python") || url.includes("/code")) {
      subject = "code";
      fullscreen = true;
    } else if (url.includes("trr")) {
      subject = "trr";
      fullscreen = true;
    } else if (url.includes("sql")) {
      subject = "sql";
      fullscreen = true;
    } else if (url.includes("aichallenge")) {
      subject = "ai-challenge";
      maximize = true;
    }

    if (subject) {
      sessionStorage.setItem("subject", subject);
      window.api.setSubject(subject);

      justEnteredSubject = true;
      shrinkLogged = false;

      setTimeout(() => {
        justEnteredSubject = false;
      }, 1000);
    }

    window.api.setFullscreen(fullscreen);
    window.api.setMaximize(!fullscreen && maximize);
  });
});

/* ===== LOG ĐỔI APP / TAB ===== */
async function updateWindowInfo() {
  try {
    const info = await window.api.getActiveWindow();
    if (!info) return;

    const currentApp = info.owner?.name || null;
    const currentTitle = info.title?.trim() || null;

    if (!currentTitle) return;
    if (currentApp === lastApp && currentTitle === lastTitle) return;

    const subject = sessionStorage.getItem("subject");
    if (!subject) return;

    const token = sessionStorage.getItem("token");
    if (!token) return;

    const time = new Date(
      Date.now() + (7 * 60 + new Date().getTimezoneOffset()) * 60000
    );

    lastApp = currentApp;
    lastTitle = currentTitle;

    await fetch(`${BASE_URL}/api/logs`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "Authorization": "Bearer " + token,
        "X-App-Token": sessionStorage.getItem("appToken") || ""
      },
      body: JSON.stringify({
        name: currentApp,
        title: currentTitle,
        subject,
        time
      })
    });

    shrinkLogged = false;

  } catch (e) {
    console.error("Tracker error:", e);
  }
}

setInterval(updateWindowInfo, 1000);

/* ===== LOG THU NHỎ MÀN HÌNH ===== */
window.api.onWindowShrinked(async ({ subject }) => {
  // chặn log nhầm khi mới vào môn
  if (shrinkLogged || justEnteredSubject) return;

  try {
    const info = await window.api.getActiveWindow();
    const token = sessionStorage.getItem("token");
    if (!token) return;

    const time = new Date(
      Date.now() + (7 * 60 + new Date().getTimezoneOffset()) * 60000
    );

    await fetch(`${BASE_URL}/api/logs`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "Authorization": "Bearer " + token,
        "X-App-Token": sessionStorage.getItem("appToken") || ""
      },
      body: JSON.stringify({
        name: info.owner?.name || null,
        title: "Thu nhỏ màn hình - " + (info.title?.trim() || ""),
        subject,
        time
      })
    });

    shrinkLogged = true;
    console.log("Log thu nhỏ màn hình");

  } catch (e) {
    console.error("Shrink log error:", e);
  }
});

/* ===== LOG CLICK ===== */
window.api.onClickedX(async ({ subject }) => {
  let done = false;

  setTimeout(() => {
    if (!done) {
      console.warn("Force close after timeout");
      window.api.allowClose();
    }
  }, 1000);

  try {
    const token = sessionStorage.getItem("token");
    if (!token) return;

    const info = await window.api.getActiveWindow();

    await fetch(`${BASE_URL}/api/logs`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "Authorization": "Bearer " + token,
        "X-App-Token": sessionStorage.getItem("appToken") || ""
      },
      body: JSON.stringify({
        name: info?.owner?.name || null,
        title: "Thoát ứng dụng - " + (info.title?.trim() || ""),
        subject,
        time: new Date().toISOString()
      })
    });

    console.log("Log click X OK");

  } catch (e) {
    console.error("Click X log error:", e);
  } finally {
    done = true;
    window.api.allowClose();
  }
});
