document.addEventListener("DOMContentLoaded", () => {
  const exitBtn = document.getElementById("exitAppBtn");
  const reloadBtn = document.getElementById("reloadBtn");
  const modal = document.getElementById("exitModal");
  const confirmBtn = document.getElementById("confirmExit");
  const cancelBtn = document.getElementById("cancelExit");
  const input = document.getElementById("confirmInput");
  const errorText = document.getElementById("errorText");

  if (!exitBtn || !window.api) return;

  let isFullscreen = false;
  let isMaximized = false;

  const updateButtons = () => {
    const show = (isFullscreen || isMaximized) ? "flex" : "none";
    if (exitBtn) exitBtn.style.display = show;
    if (reloadBtn) reloadBtn.style.display = show;
  };

  /* ===== TRẠNG THÁI WINDOW ===== */
  window.api.onFullscreenChange((v) => {
    isFullscreen = v;
    updateButtons();
  });

  window.api.onMaximizeChange((v) => {
    isMaximized = v;
    updateButtons();
  });

  /* ===== CLICK THOÁT ===== */
  exitBtn.addEventListener("click", () => {
    input.value = "";
    errorText.textContent = "";
    modal.style.display = "flex";
    input.focus();
  });

  cancelBtn.addEventListener("click", () => {
    modal.style.display = "none";
  });

  confirmBtn.addEventListener("click", async () => {
    if (input.value.trim().toLowerCase() !== "ok") {
      errorText.textContent = "Bạn phải nhập đúng chữ 'ok'";
      return;
    }

    modal.style.display = "none";

    try {
      const token = sessionStorage.getItem("token");
      const subject = sessionStorage.getItem("subject");
      const currentTitle = document.title;

      let systemAppName = "Unknown";
      try {
        const info = await window.api.getActiveWindow();
        if (info?.owner?.name) systemAppName = info.owner.name;
      } catch {}

      if (token) {
        await fetch(`${BASE_URL}/api/logs`, {
          method: "POST",
          headers: {
            "Content-Type": "application/json",
            "Authorization": "Bearer " + token,
            "X-App-Token": sessionStorage.getItem("appToken") || ""
          },
          body: JSON.stringify({
            name: systemAppName,
            subject,
            title: `Thoát hệ thống - ${currentTitle}`,
            time: new Date().toISOString()
          })
        });
      }
    } catch (err) {
      console.error("Failed to send exit log", err);
    } finally {
      window.api.allowClose();
    }
  });
});

/* ===== GIỮ LẠI CHO LOG (KHÔNG TRÔNG CHỜ CHẶN F11) ===== */
document.addEventListener("keydown", (e) => {
  if (e.key === "F11") {
    e.preventDefault();
    e.stopPropagation();
    console.log("F11 bị chặn (renderer – log only)");
  }
});
