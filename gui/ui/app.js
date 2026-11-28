/* App shell: nav, device polling, settings, photos, contacts.
   Music page logic lives in music.js (loaded after this file);
   both are classic scripts sharing one global scope. */

const $ = (id) => document.getElementById(id);
const core = window.__TAURI__.core;

async function pickFolder(title) {
  return (await core.invoke('pick_folder', { title })) || null;
}

let contactsDir = null;
let musicFolder = null;
let phoneLoaded = false;
let devicePresent = false;
let devicePollInFlight = false;
let overviewCountsInFlight = false;
let openOnConnect = false;
let openingOnConnect = false;

const SUBTITLES = {
  overview: 'Overview', music: 'Music', photos: 'Photos',
  contacts: 'Contacts', settings: 'Settings',
};

function el(tag, cls, text) {
  const n = document.createElement(tag);
  if (cls) n.className = cls;
  if (text !== undefined) n.textContent = text;
  return n;
}

function log(el_, text, err) {
  el_.textContent = text;
  el_.style.color = err ? '#ff9d9d' : '';
  el_.hidden = false;
}

function stdoutOnly(text) {
  return String(text).split('\n[stderr]\n')[0];
}

const busyActions = new Set();

function renderBusyActions() {
  const host = $('sb-action');
  const text = $('sb-action-text');
  if (!host || !text) return;
  if (!busyActions.size) {
    host.hidden = true;
    return;
  }
  const labels = [...busyActions].map((action) => action.label);
  text.textContent = labels.length === 1
    ? `${labels[0]} in progress…`
    : `${labels.length} actions in progress…`;
  host.hidden = false;
}

function beginBusyAction(btn, label, busyText = 'Working…', restoreDisabled = true) {
  if (!btn || btn.disabled) return null;
  const token = {
    btn,
    oldText: btn.textContent,
    label: label || 'Working',
    restoreDisabled,
  };
  btn.textContent = '';
  btn.append(el('span', 'spin'), busyText);
  btn.disabled = true;
  btn.setAttribute('aria-busy', 'true');
  busyActions.add(token);
  renderBusyActions();
  return token;
}

function endBusyAction(token) {
  if (!token || !busyActions.has(token)) return;
  busyActions.delete(token);
  token.btn.textContent = token.oldText;
  if (token.restoreDisabled) token.btn.disabled = false;
  token.btn.removeAttribute('aria-busy');
  renderBusyActions();
}

async function busy(btn, fn, options = {}) {
  const label = options.label || btn?.textContent?.trim() || 'Working';
  const token = beginBusyAction(
    btn,
    label,
    options.busyText || 'Working…',
    options.restoreDisabled !== false
  );
  if (!token) return;
  try { await fn(); }
  catch (e) {
    if (options.reportError !== false) toast(String(e), 'err');
  }
  finally { endBusyAction(token); }
}

function setCheckStates(count, selSize, checkbox) {
  const all = count > 0 && selSize === count;
  checkbox.checked = all;
  checkbox.indeterminate = selSize > 0 && !all;
}

/* ---------- toasts + progress ---------- */

function toast(msg, kind = 'ok') {
  if (kind === 'err') {
    return themedAlert(msg, {
      title: 'Action could not be completed',
      kind: 'error',
    });
  }
  const t = el('div', 'toast');
  t.append(el('span', 'tdot'), el('span', null, msg));
  const host = $('toasts');
  if (host) host.append(t);
  const sb = $('sb-text');
  if (sb) sb.textContent = msg; // mirror in the statusbar; pollDevice rewrites it within 4s
  if (kind === 'err') {
    t.style.cursor = 'pointer';
    t.title = 'Click to dismiss';
    t.onclick = () => t.remove();
  } else {
    setTimeout(() => { t.classList.add('out'); setTimeout(() => t.remove(), 400); }, 5000);
  }
  return t;
}

/* ---------- themed dialogs ---------- */

let themedDialogClose = null;

function openThemedDialog({ title = 'iPhoneMagic', message = '', kind = 'info', confirm = false,
  confirmLabel = 'Continue', cancelLabel = 'Cancel', closeLabel = 'Close' } = {}) {
  if (themedDialogClose) themedDialogClose(false);
  const previousFocus = document.activeElement;
  const back = el('div', 'dlg-back');
  const card = el('section', `dlg ui-dialog ${kind}`);
  const heading = el('div', 'ui-dialog-heading');
  const icon = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  icon.setAttribute('class', 'ui-dialog-icon');
  icon.setAttribute('aria-hidden', 'true');
  const use = document.createElementNS('http://www.w3.org/2000/svg', 'use');
  use.setAttribute('href', `icons.svg#icon-${kind === 'error' ? 'alert' : kind === 'success' ? 'check' : 'alert'}`);
  icon.append(use);
  heading.append(icon, el('h2', null, title));

  const body = el('p', 'ui-dialog-message', message);
  const actions = el('div', 'row dlg-row ui-dialog-actions');
  const cancel = confirm ? el('button', 'ghost', cancelLabel) : null;
  const primary = el('button', confirm && kind === 'error' ? 'danger' : 'act', confirm ? confirmLabel : closeLabel);
  if (cancel) {
    cancel.type = 'button';
    actions.append(cancel);
  }
  primary.type = 'button';
  actions.append(primary);
  card.setAttribute('role', 'dialog');
  card.setAttribute('aria-modal', 'true');
  card.setAttribute('aria-labelledby', 'ui-dialog-title');
  heading.querySelector('h2').id = 'ui-dialog-title';
  card.append(heading, body, actions);
  back.append(card);

  return new Promise((resolve) => {
    let closed = false;
    const done = (value) => {
      if (closed) return;
      closed = true;
      back.remove();
      document.removeEventListener('keydown', onKey);
      if (themedDialogClose === close) themedDialogClose = null;
      if (previousFocus && typeof previousFocus.focus === 'function') previousFocus.focus();
      resolve(value);
    };
    const close = (value = false) => done(value);
    const onKey = (event) => {
      if (event.key === 'Escape') done(false);
      if (event.key === 'Enter' && !confirm) done(true);
    };
    primary.onclick = () => done(confirm ? true : true);
    if (cancel) cancel.onclick = () => done(false);
    back.onmousedown = (event) => { if (event.target === back) done(false); };
    document.addEventListener('keydown', onKey);
    themedDialogClose = close;
    document.body.append(back);
    (cancel || primary).focus();
  });
}

function themedAlert(message, options = {}) {
  return openThemedDialog({ ...options, message, confirm: false });
}

function themedConfirm(message, options = {}) {
  return openThemedDialog({ ...options, message, confirm: true });
}

function setProgress(done, total, label) {
  $('sb-progress').hidden = false;
  $('sb-fill').style.width = (total ? Math.round((done / total) * 100) : 0) + '%';
  $('sb-prog-text').textContent = total
    ? `${label} ${done} of ${total}` : label;
}

function endProgress() {
  setTimeout(() => { $('sb-progress').hidden = true; }, 1200);
}

function renderOverviewCount(id, value) {
  const node = $(id);
  if (!node) return;
  node.textContent = Number.isFinite(Number(value)) ? Number(value).toLocaleString() : '—';
}

function renderOverviewTotal(id, local, phone) {
  const node = $(id);
  if (!node) return;
  const localCount = Number(local);
  const phoneCount = Number(phone);
  node.textContent = Number.isFinite(localCount) && Number.isFinite(phoneCount)
    ? (localCount + phoneCount).toLocaleString()
    : '—';
}

function renderOverviewCounts(counts) {
  renderOverviewCount('overview-music-local', counts?.local_music);
  renderOverviewCount('overview-music-phone', counts?.phone_music);
  renderOverviewTotal('overview-music-total', counts?.local_music, counts?.phone_music);
  renderOverviewCount('overview-photos-local', counts?.local_photos);
  renderOverviewCount('overview-photos-phone', counts?.phone_photos);
  renderOverviewTotal('overview-photos-total', counts?.local_photos, counts?.phone_photos);
  renderOverviewCount('overview-contacts-local', counts?.local_contacts);
  renderOverviewCount('overview-contacts-phone', counts?.phone_contacts);
  renderOverviewTotal('overview-contacts-total', counts?.local_contacts, counts?.phone_contacts);
}

async function refreshOverviewCounts() {
  if (overviewCountsInFlight) return;
  overviewCountsInFlight = true;
  try {
    const photosDir = await core.invoke('get_photos_folder').catch(() => null);
    const counts = await core.invoke('overview_counts', {
      musicDir: musicFolder,
      photosDir,
      contactsDir,
      includePhone: devicePresent,
    });
    renderOverviewCounts(counts);
  } catch (error) {
    console.warn('Could not refresh Overview library counts', error);
  } finally {
    overviewCountsInFlight = false;
  }
}

const evt = window.__TAURI__.event;
evt.listen('add-progress', (e) => {
  const { done, total, file } = e.payload;
  setProgress(done, total, file ? `Uploading ${file} —` : 'Uploading');
});
evt.listen('remove-progress', (e) => {
  const { done, total, file } = e.payload;
  setProgress(done, total, file ? `Removing ${file} —` : 'Removing');
});

async function pollDevice() {
  if (devicePollInFlight) return;
  devicePollInFlight = true;
  try {
    const s = await core.invoke('device_status');
    const wasPresent = devicePresent;
    devicePresent = !!s.present;
    if (s.present && !wasPresent) window.dispatchEvent(new Event('device-connected'));
    if (s.present !== wasPresent) void refreshOverviewCounts();
    $('pill-text').textContent = s.present
      ? `${s.name || 'iPhone'} · ${s.model || 'connected'}`
      : 'Not connected';
    $('pill-dot').className = 'dot ' + (s.present ? 'ok' : 'err');
    $('sb-dot').className = 'dot ' + (s.present ? 'ok' : 'err');
    $('sb-text').textContent = s.present ? devicePowerLabel(s) : 'Not connected.';
    const rows = $('dev-rows');
    if (!rows) return;
    rows.textContent = '';
    if (s.present) {
      const facts = [
        ['Name', s.name], ['Model', s.model], ['iOS', s.version],
        ['UDID', s.udid],
        ['Battery', Number.isFinite(Number(s.battery_level)) ? `${s.battery_level}%` : 'unknown'],
        ['Power', devicePowerLabel(s)],
      ];
      for (const [k, v] of facts) {
        if (v === undefined || v === null || v === '') continue;
        const tr = el('tr');
        tr.append(el('td', null, k), el('td', null, String(v)));
        rows.append(tr);
      }
    } else {
      const tr = el('tr');
      const td = el('td', 'hint', 'no phone detected — connect via USB and unlock');
      td.colSpan = 2;
      tr.append(td);
      rows.append(tr);
    }
    renderDeviceBattery(s);
  } catch { /* device_status can fail while services settle */ }
  finally { devicePollInFlight = false; }
}

function devicePowerLabel(status) {
  if (!status?.present) return 'Not connected';
  const level = Number.isFinite(Number(status.battery_level)) ? ` · ${status.battery_level}%` : '';
  if (status.charging === true) return `Charging${level}`;
  if (status.external_connected === true && status.fully_charged === true) return `Connected · fully charged${level}`;
  if (status.external_connected === true) return `Connected · not charging${level}`;
  return `Connected · not charging${level}`;
}

function renderDeviceBattery(status) {
  const panel = $('device-battery');
  if (!panel) return;
  if (!status?.present) {
    panel.hidden = true;
    return;
  }
  panel.hidden = false;
  const percent = Number(status.battery_level);
  const hasLevel = Number.isFinite(percent);
  $('device-battery-percent').textContent = hasLevel ? `${percent}%` : '—';
  $('device-battery-status').textContent = hasLevel
    ? devicePowerLabel(status)
    : `${devicePowerLabel(status)} · battery level unavailable`;
  const bar = $('device-battery-bar');
  const remaining = $('device-battery-remaining');
  bar.hidden = !hasLevel;
  if (hasLevel) {
    const level = Math.max(0, Math.min(100, percent));
    bar.setAttribute('aria-valuenow', String(level));
    remaining.style.width = `${100 - level}%`;
  }
}

window.addEventListener('device-connected', async () => {
  if (!openOnConnect || openingOnConnect) return;
  openingOnConnect = true;
  try {
    await core.invoke('focus_main_window');
    document.querySelector('.nav-row[data-page="overview"]')?.click();
    toast('iPhone connected — iPhoneMagic is ready.');
  } catch (error) {
    console.warn('Could not focus iPhoneMagic after connection', error);
  } finally {
    openingOnConnect = false;
  }
});

window.addEventListener('photos-folder-changed', () => void refreshOverviewCounts());

/* ---------- navigation ---------- */

document.querySelectorAll('.nav-row').forEach((r) => {
  r.onclick = () => {
    document.querySelectorAll('.nav-row').forEach((n) => n.classList.remove('active'));
    r.classList.add('active');
    document.querySelectorAll('.page').forEach((p) => p.classList.remove('active'));
    $('page-' + r.dataset.page).classList.add('active');
    $('crumb').textContent = SUBTITLES[r.dataset.page] || '';
    if (r.dataset.page === 'music' && !phoneLoaded && devicePresent) {
      busy($('phone-refresh'), refreshPhone);
    }
    if (r.dataset.page === 'contacts') window.dispatchEvent(new Event('contacts-page-opened'));
    if (r.dataset.page === 'settings') window.dispatchEvent(new Event('contacts-settings-opened'));
    if (r.dataset.page === 'overview') void refreshOverviewCounts();
  };
});

document.querySelectorAll('.subtabs').forEach((group) => {
  const page = group.closest('.page');
  const panes = page ? page.querySelectorAll('.tabpane') : [];
  group.querySelectorAll('.subtab').forEach((b) => {
    b.onclick = () => {
      group.querySelectorAll('.subtab').forEach((n) => n.classList.remove('active'));
      b.classList.add('active');
      panes.forEach((p) => p.classList.remove('active'));
      page?.querySelector(`#tab-${b.dataset.tab}`)?.classList.add('active');
      // A phone tab is a live device view. Refresh it whenever the user
      // returns to it so an upload made from Local cannot leave an old
      // snapshot on screen.
      if (page?.id === 'page-music' && b.dataset.tab === 'phone' && devicePresent) {
        busy($('phone-refresh'), refreshPhone);
      }
    };
  });
});

/* ---------- settings ---------- */

async function loadSettings() {
  try { musicFolder = await core.invoke('get_music_folder'); }
  catch { musicFolder = null; }
  try { contactsDir = await core.invoke('get_contacts_folder'); }
  catch { contactsDir = null; }
  try { openOnConnect = !!(await core.invoke('get_open_on_connect')); }
  catch { openOnConnect = false; }
  if (!musicFolder) musicFolder = null;
  if (!contactsDir) contactsDir = null;
  $('st-folder').textContent = musicFolder || 'not set';
  $('st-contacts-folder').textContent = contactsDir || 'not set';
  $('local-folder').textContent = musicFolder
    ? `folder: ${musicFolder}` : 'not set — choose it in Settings';
  $('sync-folder').textContent = `folder: ${musicFolder || 'not set'}`;
  $('music-folder-hint').textContent = musicFolder ? `· ${musicFolder}` : '';
  const openOnConnectToggle = $('st-open-on-connect');
  if (openOnConnectToggle) openOnConnectToggle.checked = openOnConnect;
}

$('st-pick').onclick = () => busy($('st-pick'), async () => {
  const dir = await pickFolder('Choose your iPhoneMagic music folder');
  if (!dir) return;
  await core.invoke('set_music_folder', { path: dir });
  await loadSettings();
  window.dispatchEvent(new Event('music-folder-changed'));
  void refreshOverviewCounts();
});

$('st-contacts-pick').onclick = () => busy($('st-contacts-pick'), async () => {
  const dir = await pickFolder('Choose where contacts are saved');
  if (!dir) return;
  await core.invoke('set_contacts_folder', { path: dir });
  contactsDir = dir;
  $('st-contacts-folder').textContent = dir;
  window.dispatchEvent(new Event('contacts-folder-changed'));
  void refreshOverviewCounts();
  toast('Contacts folder saved.');
});

$('st-open-on-connect').onchange = async (event) => {
  const toggle = event.currentTarget;
  const requested = toggle.checked;
  toggle.disabled = true;
  try {
    await core.invoke('set_open_on_connect', { enabled: requested });
    openOnConnect = requested;
    toast(requested
      ? 'Auto-open enabled. iPhoneMagic will open when an iPhone connects.'
      : 'Auto-open disabled.');
  } catch (error) {
    toggle.checked = !requested;
    openOnConnect = !requested;
    themedAlert(String(error), { title: 'Could not save connection setting' });
  } finally {
    toggle.disabled = false;
  }
};

/* ---------- startup ---------- */

async function initializeApp() {
  await loadSettings();
  window.dispatchEvent(new Event('music-folder-ready'));
  await pollDevice();
  void refreshOverviewCounts();
  setInterval(pollDevice, 4000);
}

initializeApp();
