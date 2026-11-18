// Giao diện cửa sổ chính. Mọi việc thật (gọi server, giám sát) nằm ở Rust; file này chỉ hiển thị.
'use strict';

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (id) => document.getElementById(id);
const SCREENS = ['login', 'exams', 'consent', 'running', 'ended'];

let currentUser = null;
let selectedExam = null;
let runningExam = null;
let timerHandle = null;
let toastTimer = null;
let lastFocus = null;

// ---------- Tiện ích ----------

function show(name) {
  for (const s of SCREENS) $('screen-' + s).hidden = s !== name;
  $('main').scrollTop = 0;
}

const pad = (n) => String(n).padStart(2, '0');

function hhmm(d) {
  return `${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function dayLabel(d) {
  const today = new Date();
  return d.toDateString() === today.toDateString() ? 'Hôm nay' : `${pad(d.getDate())}/${pad(d.getMonth() + 1)}`;
}

function timeRange(exam) {
  const s = new Date(exam.startTime);
  const e = new Date(exam.endTime);
  return `${dayLabel(s)}, ${hhmm(s)} – ${hhmm(e)}`;
}

/** Nhãn chế độ cửa sổ thi (thay cho môn học, server không còn gửi môn). */
function modeLabel(mode) {
  return mode === 'MAXIMIZED' ? 'Cửa sổ lớn' : 'Toàn màn hình';
}

function svg(name) {
  return `<svg aria-hidden="true"><use href="#i-${name}"/></svg>`;
}

function escapeHtml(s) {
  return String(s).replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]);
}

function busy(btn, on) {
  btn.classList.toggle('is-busy', on);
  btn.disabled = on;
  btn.setAttribute('aria-busy', String(on));
}

function toast(text) {
  $('toastText').textContent = text;
  $('toast').hidden = !text;
  clearTimeout(toastTimer);
  if (text) toastTimer = setTimeout(() => ($('toast').hidden = true), 7000);
}
$('toastClose').addEventListener('click', () => toast(''));

function initials(name) {
  const parts = String(name || '').trim().split(/\s+/);
  if (!parts[0]) return '?';
  return (parts.length > 1 ? parts[0][0] + parts[parts.length - 1][0] : parts[0].slice(0, 2)).toUpperCase();
}

function setUser(user) {
  currentUser = user;
  $('account').hidden = !user;
  if (!user) return;
  const name = user.fullname || user.username;
  $('accountName').textContent = name;
  $('avatar').textContent = initials(name);
  $('greeting').textContent = `Xin chào ${name}`;
}

// ---------- Hộp thoại (giữ focus bên trong) ----------

function openModal(id, focusId) {
  lastFocus = document.activeElement;
  $(id).hidden = false;
  setTimeout(() => $(focusId).focus(), 30);
}

function closeModal(id) {
  $(id).hidden = true;
  if (lastFocus && document.contains(lastFocus)) lastFocus.focus();
}

document.addEventListener('keydown', (e) => {
  const modal = [...document.querySelectorAll('.modal')].find((m) => !m.hidden);
  if (!modal) return;
  if (e.key === 'Escape' && modal.id === 'confirmExit') {
    e.preventDefault();
    $('confirmExitNo').click();
  }
  if (e.key === 'Tab') {
    const items = [...modal.querySelectorAll('button, input')].filter((el) => !el.disabled);
    if (!items.length) return;
    const first = items[0];
    const last = items[items.length - 1];
    if (e.shiftKey && document.activeElement === first) { e.preventDefault(); last.focus(); }
    else if (!e.shiftKey && document.activeElement === last) { e.preventDefault(); first.focus(); }
  }
});

// ---------- Đăng nhập ----------

$('togglePassword').addEventListener('click', () => {
  const input = $('password');
  const reveal = input.type === 'password';
  input.type = reveal ? 'text' : 'password';
  $('togglePassword').setAttribute('aria-pressed', String(reveal));
  $('togglePassword').setAttribute('aria-label', reveal ? 'Ẩn mật khẩu' : 'Hiện mật khẩu');
  $('togglePassword').innerHTML = svg(reveal ? 'eye-off' : 'eye');
});

$('loginForm').addEventListener('submit', async (e) => {
  e.preventDefault();
  $('loginError').textContent = '';
  if (!$('username').value.trim() || !$('password').value) {
    $('loginError').textContent = 'Vui lòng nhập mã sinh viên và mật khẩu';
    return;
  }
  busy($('loginBtn'), true);
  try {
    const user = await invoke('login', { username: $('username').value, password: $('password').value });
    $('password').value = '';
    setUser(user);
    await loadExams();
  } catch (err) {
    $('loginError').textContent = String(err);
    $('password').select();
  } finally {
    busy($('loginBtn'), false);
  }
});

$('logoutBtn').addEventListener('click', async () => {
  try {
    await invoke('logout');
    setUser(null);
    show('login');
    $('username').focus();
  } catch (err) {
    toast(String(err));
  }
});

// ---------- Danh sách ca thi ----------

function examCard(exam) {
  const now = Date.now();
  const started = new Date(exam.startTime).getTime() <= now;
  const status = started
    ? `<span class="chip chip-live">${svg('clock')}Đang diễn ra</span>`
    : `<span class="chip chip-soon">${svg('clock')}Bắt đầu lúc ${hhmm(new Date(exam.startTime))}</span>`;
  const ide = exam.idePolicy === 'VSCODE_OPTIONAL' ? `<span class="chip chip-ide">${svg('code')}Được dùng VS Code</span>` : '';
  const btn = document.createElement('button');
  btn.className = 'exam';
  btn.innerHTML = `
    <span class="exam-icon">${svg('calendar')}</span>
    <span class="exam-body">
      <span class="exam-name">${escapeHtml(exam.name)}</span>
      <span class="exam-meta">${svg('clock')}${timeRange(exam)}</span>
      <span class="exam-tags">${status}${ide}</span>
    </span>
    <span class="chev">${svg('chevron')}</span>`;
  btn.addEventListener('click', () => openConsent(exam));
  return btn;
}

async function loadExams() {
  show('exams');
  $('examsError').hidden = true;
  $('examsEmpty').hidden = true;
  $('examList').innerHTML = '<div class="skeleton"></div><div class="skeleton"></div>';
  $('refreshBtn').disabled = true;
  try {
    const exams = await invoke('list_exams');
    $('examList').innerHTML = '';
    exams.forEach((exam) => $('examList').append(examCard(exam)));
    $('examsEmpty').hidden = exams.length > 0;
  } catch (err) {
    $('examList').innerHTML = '';
    $('examsError').textContent = String(err);
    $('examsError').hidden = false;
  } finally {
    $('refreshBtn').disabled = false;
  }
}

$('refreshBtn').addEventListener('click', loadExams);

// ---------- Đồng ý và bắt đầu ----------

function openConsent(exam) {
  selectedExam = exam;
  $('consentSubject').textContent = modeLabel(exam.windowMode);
  $('consentTitle').textContent = exam.name;
  $('consentTime').textContent = timeRange(exam);
  $('consentIde').hidden = exam.idePolicy !== 'VSCODE_OPTIONAL';
  $('consentCheck').checked = false;
  $('startBtn').disabled = true;
  $('startError').textContent = '';
  show('consent');
}

$('consentCheck').addEventListener('change', () => ($('startBtn').disabled = !$('consentCheck').checked));
$('consentBack').addEventListener('click', loadExams);

$('startBtn').addEventListener('click', async () => {
  $('startError').textContent = '';
  busy($('startBtn'), true);
  try {
    const started = await invoke('start_exam', { examId: selectedExam.id });
    enterRunning(selectedExam, started.ideAllowed);
  } catch (err) {
    $('startError').textContent = String(err);
  } finally {
    busy($('startBtn'), false);
    $('startBtn').disabled = !$('consentCheck').checked;
  }
});

// ---------- Đang làm bài ----------

function enterRunning(exam, ideAllowed) {
  runningExam = exam;
  $('runSubject').textContent = exam ? modeLabel(exam.windowMode) : 'Bài thi';
  $('runTitle').textContent = exam ? exam.name : 'Bài thi đang mở';
  $('endAt').textContent = exam ? hhmm(new Date(exam.endTime)) : '--:--';
  $('ideBtn').hidden = !ideAllowed;
  setStatus({ link: 'Unknown', pending: 0 });
  clearInterval(timerHandle);
  tick();
  timerHandle = setInterval(tick, 1000);
  show('running');
}

function tick() {
  if (!runningExam) return;
  const left = Math.max(0, new Date(runningExam.endTime).getTime() - Date.now());
  const s = Math.floor(left / 1000);
  $('remaining').textContent = `${pad(Math.floor(s / 3600))}:${pad(Math.floor((s % 3600) / 60))}:${pad(s % 60)}`;
  document.querySelector('.timer').classList.toggle('low', s < 600);
}

const LINK = {
  Online: { text: 'Đã kết nối', cls: 'ok', badge: 'Đang giám sát', badgeCls: '' },
  Offline: { text: 'Mất kết nối, đang lưu tạm', cls: 'warn', badge: 'Mất kết nối', badgeCls: 'warn' },
  AuthExpired: { text: 'Cần đăng nhập lại', cls: 'err', badge: 'Hết phiên đăng nhập', badgeCls: 'err' },
  Unknown: { text: 'Đang kết nối...', cls: '', badge: 'Đang kết nối', badgeCls: 'warn' },
};

function setStatus(s) {
  const l = LINK[s.link] || LINK.Unknown;
  $('statLink').className = 'stat ' + l.cls;
  $('linkText').textContent = l.text;
  $('liveBadge').className = 'badge-live ' + l.badgeCls;
  $('liveBadge').lastChild.textContent = l.badge;
  $('pendingText').textContent = s.pending > 0 ? `${s.pending} sự kiện` : 'Đã gửi hết';
  if (s.ideAllowed !== undefined) $('ideBtn').hidden = !s.ideAllowed;
  if (s.ideRunning !== undefined && !$('ideBtn').classList.contains('is-busy')) {
    $('ideBtn').disabled = s.ideRunning;
    $('ideBtn').querySelector('.label').textContent = s.ideRunning ? 'VS Code của bài thi đang mở' : 'Mở VS Code của bài thi';
  }
}

$('backToExam').addEventListener('click', () => invoke('focus_exam'));

$('ideBtn').addEventListener('click', async () => {
  busy($('ideBtn'), true);
  $('ideBtn').querySelector('.label').textContent = 'Đang chuẩn bị VS Code...';
  try {
    await invoke('open_ide');
  } catch (err) {
    toast(String(err));
  } finally {
    busy($('ideBtn'), false);
    $('ideBtn').querySelector('.label').textContent = 'Mở VS Code của bài thi';
  }
});

$('exitBtn').addEventListener('click', () => openModal('confirmExit', 'confirmExitNo'));

$('confirmExitNo').addEventListener('click', () => {
  closeModal('confirmExit');
  invoke('focus_exam');
});

$('confirmExitYes').addEventListener('click', async () => {
  busy($('confirmExitYes'), true);
  $('confirmExitNo').disabled = true;
  try {
    await invoke('exit_exam');
  } catch (err) {
    toast(String(err));
  } finally {
    busy($('confirmExitYes'), false);
    $('confirmExitNo').disabled = false;
    $('confirmExit').hidden = true;
  }
});

// ---------- Đăng nhập lại ----------

$('reloginForm').addEventListener('submit', async (e) => {
  e.preventDefault();
  $('reloginError').textContent = '';
  busy($('reloginBtn'), true);
  try {
    await invoke('relogin', { password: $('reloginPassword').value });
    $('reloginPassword').value = '';
    closeModal('relogin');
  } catch (err) {
    $('reloginError').textContent = String(err);
  } finally {
    busy($('reloginBtn'), false);
  }
});

// ---------- Sự kiện từ Rust ----------

listen('exam-status', (e) => setStatus(e.payload));
listen('auth-expired', () => openModal('relogin', 'reloginPassword'));
listen('confirm-exit', () => openModal('confirmExit', 'confirmExitNo'));
listen('notice', (e) => toast(e.payload));
listen('exam-ended', (e) => {
  const p = e.payload;
  clearInterval(timerHandle);
  runningExam = null;
  $('relogin').hidden = true;
  $('confirmExit').hidden = true;
  const clean = p.pendingLeft === 0 && p.endedOnServer;
  $('resultIcon').className = 'result-icon' + (clean ? '' : ' warn');
  $('resultIcon').innerHTML = svg(clean ? 'check' : 'alert');
  $('endedTitle').textContent = p.reason === 'SERVER_ENDED' ? 'Ca thi đã kết thúc' : 'Đã kết thúc bài thi';
  const why = p.reason === 'SERVER_ENDED'
    ? 'Hết giờ thi hoặc lần làm bài đã được mở trên máy khác.'
    : 'Bạn đã thoát bài thi.';
  const sent = p.pendingLeft > 0
    ? ` Còn ${p.pendingLeft} sự kiện chưa gửi được, ứng dụng sẽ tự gửi bù ở lần đăng nhập sau.`
    : ' Toàn bộ dữ liệu giám sát đã được gửi về máy chủ.';
  $('endedText').textContent = why + sent;
  show('ended');
});

$('endedOk').addEventListener('click', loadExams);

// ---------- Khởi động ----------

(async function init() {
  try {
    const info = await invoke('app_info');
    $('footer').textContent = `Phiên bản ${info.version}` + (info.vscodeInstalled ? '' : ' · Máy chưa cài VS Code');
    setUser(info.user);
    if (info.inExam) enterRunning(null, false);
    else if (info.user) await loadExams();
    else {
      show('login');
      $('username').focus();
    }
  } catch (err) {
    show('login');
    toast(String(err));
  }
})();
