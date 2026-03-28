let lastApp = null;
let lastTitle = null;

async function updateWindowInfo() {
  try {
    const info = await window.api.getActiveWindow();
    if (!info) return;

    const currentApp = info.owner?.name || null;
    const currentTitle = info.title?.trim() || null;

    // Không gửi nếu không có title
    if (!currentTitle) return;

    // Không gửi nếu không đổi tab/window
    if (currentApp === lastApp && currentTitle === lastTitle) return;

    // Lấy subject từ sessionStorage
    const subject = sessionStorage.getItem("subject");
    if (!subject) return; // chưa chọn môn → không log

    const token = sessionStorage.getItem("token");
    if (!token) {
      console.warn("No token found, skip sending log");
      return;
    }

    const time = new Date(
      Date.now() + (7 * 60 + new Date().getTimezoneOffset()) * 60000
    );

    // Update trạng thái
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

  } catch (e) {
    console.error("Tracker error:", e);
  }
}

// Check nhanh nhưng không spam
setInterval(updateWindowInfo, 1000);
