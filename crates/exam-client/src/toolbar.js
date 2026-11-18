// Thanh công cụ chèn vào trang thi (chạy trên mọi trang, trước script của trang).
// Trang thi là web từ xa nên không có IPC: lệnh gửi về ứng dụng bằng cách điều hướng tới
// https://exam-client.invalid/<lệnh>, ứng dụng chặn điều hướng đó và xử lý.
// Ứng dụng cập nhật trạng thái bằng cách gọi window.__examClient.status({...}).
(function () {
  if (window.top !== window || window.__examClient) return;

  var CONTROL = 'https://exam-client.invalid/';
  var state = { link: 'Unknown', pending: 0, ideAllowed: false, ideRunning: false, message: '' };
  var root = null;
  var els = {};

  function send(action) {
    window.location.href = CONTROL + action;
  }

  function mount() {
    if (root || !document.documentElement) return;
    var host = document.createElement('div');
    host.setAttribute('data-exam-client', '');
    host.style.cssText = 'position:fixed;right:0;bottom:0;width:0;height:0;z-index:2147483647;';
    root = host.attachShadow({ mode: 'closed' });
    var ICON = {
      reload: '<path d="M21 12a9 9 0 1 1-3-6.7L21 8"/><path d="M21 3v5h-5"/>',
      code: '<path d="m16 18 6-6-6-6"/><path d="m8 6-6 6 6 6"/>',
      exit: '<path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4"/><path d="m16 17 5-5-5-5"/><path d="M21 12H9"/>',
      shield: '<path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"/>',
    };
    function icon(name) {
      return '<svg viewBox="0 0 24 24" aria-hidden="true">' + ICON[name] + '</svg>';
    }
    root.innerHTML =
      '<style>' +
      ':host{all:initial}' +
      '.bar{position:fixed;right:16px;bottom:16px;display:flex;align-items:center;gap:4px;padding:5px;' +
      'background:rgba(15,36,64,.94);color:#fff;border:1px solid rgba(255,255,255,.12);border-radius:14px;' +
      'font:13px/1.2 "Segoe UI Variable Text","Segoe UI",system-ui,sans-serif;' +
      'box-shadow:0 10px 30px rgba(15,23,42,.35);backdrop-filter:blur(8px);user-select:none}' +
      '.status{display:flex;align-items:center;gap:8px;padding:0 10px 0 8px;height:34px;max-width:280px}' +
      '.status svg{width:16px;height:16px;opacity:.85}' +
      '.dot{flex:none;width:8px;height:8px;border-radius:50%;background:#94a3b8;box-shadow:0 0 0 3px rgba(148,163,184,.25)}' +
      '.dot.Online{background:#22c55e;box-shadow:0 0 0 3px rgba(34,197,94,.25)}' +
      '.dot.Offline{background:#f59e0b;box-shadow:0 0 0 3px rgba(245,158,11,.25)}' +
      '.dot.AuthExpired{background:#ef4444;box-shadow:0 0 0 3px rgba(239,68,68,.25)}' +
      '.txt{white-space:nowrap;overflow:hidden;text-overflow:ellipsis;font-weight:600}' +
      '.sep{width:1px;height:22px;background:rgba(255,255,255,.16);margin:0 2px}' +
      'button{display:inline-flex;align-items:center;gap:6px;height:34px;padding:0 10px;border:0;border-radius:10px;' +
      'font:600 13px "Segoe UI Variable Text","Segoe UI",system-ui,sans-serif;color:#fff;background:transparent;cursor:pointer;' +
      'transition:background .15s}' +
      'button:hover:not(:disabled){background:rgba(255,255,255,.12)}' +
      'button:focus-visible{outline:2px solid #93c5fd;outline-offset:1px}' +
      'button:disabled{opacity:.6;cursor:default}' +
      'button.exit{background:#dc2626}button.exit:hover{background:#b91c1c}' +
      'button.icon{width:34px;padding:0;justify-content:center}' +
      'svg{width:16px;height:16px;fill:none;stroke:currentColor;stroke-width:2;stroke-linecap:round;stroke-linejoin:round}' +
      '[hidden]{display:none!important}' +
      '</style>' +
      '<div class="bar" role="toolbar" aria-label="Ứng dụng thi PTIT">' +
      '<div class="status" title="Trạng thái giám sát">' + icon('shield') + '<span class="dot" aria-hidden="true"></span><span class="txt" aria-live="polite"></span></div>' +
      '<span class="sep" aria-hidden="true"></span>' +
      '<button data-a="reload" class="icon" title="Tải lại trang" aria-label="Tải lại trang">' + icon('reload') + '</button>' +
      '<button data-a="ide" hidden>' + icon('code') + '<span class="ide-label">Mở VS Code</span></button>' +
      '<button data-a="exit" class="exit" title="Kết thúc làm bài">' + icon('exit') + '<span>Kết thúc</span></button>' +
      '</div>';
    els.dot = root.querySelector('.dot');
    els.txt = root.querySelector('.txt');
    els.ide = root.querySelector('[data-a="ide"]');
    root.querySelector('[data-a="reload"]').addEventListener('click', function () { window.location.reload(); });
    els.ide.addEventListener('click', function () { send('open-ide'); });
    root.querySelector('[data-a="exit"]').addEventListener('click', function () { api.requestExit(); });
    document.documentElement.appendChild(host);
    render();
  }

  function render() {
    if (!root) return;
    els.dot.className = 'dot ' + state.link;
    var text = state.message;
    if (!text) {
      if (state.link === 'Offline') text = 'Mất kết nối, đang lưu tạm ' + state.pending + ' sự kiện';
      else if (state.link === 'AuthExpired') text = 'Hết phiên đăng nhập, xem cửa sổ ứng dụng';
      else if (state.link === 'Online') text = 'Đang giám sát';
      else text = 'Đang kết nối...';
    }
    els.txt.textContent = text;
    els.ide.hidden = !state.ideAllowed;
    els.ide.querySelector('.ide-label').textContent = state.ideRunning ? 'VS Code đang mở' : 'Mở VS Code';
    els.ide.disabled = state.ideRunning;
  }

  var api = {
    status: function (s) {
      for (var k in s) state[k] = s[k];
      render();
    },
    // Xác nhận thoát hiển thị ở cửa sổ ứng dụng (không dùng confirm() vì nó chặn cả trang thi).
    requestExit: function () {
      send('exit-request');
    },
  };
  Object.defineProperty(window, '__examClient', { value: api, writable: false, configurable: false });

  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', mount);
  else mount();
})();
