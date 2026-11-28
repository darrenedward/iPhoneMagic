/* Music page: phone library + playlist navigation, local library, sync.
   Shares globals (el, log, busy, core, devicePresent…) with app.js, which
   loads first; both are classic scripts in one shared scope. */

let phoneTracks = [], phoneSel = new Set();
let phoneRefreshInProgress = false;
let playlists = [];
let phoneView = null; // null = All songs, otherwise a playlist name
let phoneSearch = '';
let phoneGenreFilter = null;
let phoneSortKey = 'title';
let phoneSortDirection = 'asc';
let localTracks = [], localSel = new Set();
let localGenreFilter = null;
let pickedFiles = [];
let artworkRepairRunning = false;
let artworkBusyToken = null;
const artworkProgressRows = new Map();
let currentLocalTrack = null;
let currentPhoneTrack = null;
let trashArmedUntil = 0;
let trashArmTimer = null;
let localAudioUrl = null;
let phoneAudioPath = null;
let audioLoadInProgress = false;
let audioSourceToken = 0;
let localSortKey = 'artist';
let localSortDirection = 'asc';
const musicViews = {
  phone: loadMusicView('phone'),
  local: loadMusicView('local'),
};
const musicArtworkCache = new Map();
let musicArtworkObserver = null;
const musicArtworkLoading = new Set();
const musicArtworkRefreshPending = {
  phone: new Set(),
  local: new Set(),
};

function markMusicArtworkRefresh(source) {
  for (const key of musicArtworkCache.keys()) {
    if (key.startsWith(source + ':')) musicArtworkCache.delete(key);
  }
  musicArtworkRefreshPending[source].clear();
}

function loadMusicView(kind) {
  try {
    const saved = JSON.parse(localStorage.getItem('iphonemagic-music-view-' + kind) || 'null');
    return { mode: saved?.mode === 'details' ? 'details' : 'artwork' };
  } catch {
    return { mode: 'artwork' };
  }
}

function updateMusicViewControls(kind) {
  const view = musicViews[kind];
  const artwork = $(kind + '-artwork-view');
  const details = $(kind + '-details-view');
  artwork.classList.toggle('active', view.mode === 'artwork');
  details.classList.toggle('active', view.mode === 'details');
  artwork.setAttribute('aria-pressed', String(view.mode === 'artwork'));
  details.setAttribute('aria-pressed', String(view.mode === 'details'));
}

function setMusicView(kind, mode) {
  musicViews[kind].mode = mode;
  try { localStorage.setItem('iphonemagic-music-view-' + kind, JSON.stringify(musicViews[kind])); } catch { /* optional preference */ }
  if (kind === 'phone') renderPhone();
  else renderLocal();
}

function artworkStatus(track, source) {
  return source === 'phone'
    ? (track.artworkPath ? 'present' : 'missing')
    : (track.artwork === 'present' ? 'present' : 'missing');
}

function artworkIcon() {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  svg.setAttribute('aria-hidden', 'true');
  const use = document.createElementNS('http://www.w3.org/2000/svg', 'use');
  use.setAttribute('href', 'icons.svg#icon-music');
  svg.append(use);
  return svg;
}

function musicArtworkCell(track, source) {
  const td = el('td', 'c-artwork');
  const status = artworkStatus(track, source);
  if (musicViews[source].mode === 'details') {
    td.append(el('span', 'badge art-' + status, status === 'present' ? 'present' : 'missing'));
    return td;
  }
  const thumb = el('div', 'music-art-thumb');
  thumb.setAttribute('role', 'img');
  thumb.setAttribute('aria-label', status === 'present'
    ? (track.artist || 'Unknown artist') + ' — ' + (track.title || 'Untitled') + ' artwork'
    : 'Artwork missing');
  if (status !== 'present') {
    thumb.classList.add('missing');
    thumb.append(artworkIcon(), el('span', null, 'Missing'));
    td.append(thumb);
    return td;
  }
  thumb.classList.add('loading');
  thumb.dataset.artworkSource = source;
  thumb.dataset.artworkKey = source === 'phone' ? track.artworkPath : track.path;
  thumb.dataset.artworkTitle = [track.artist, track.title].filter(Boolean).join(' — ') || 'Artwork';
  thumb.append(el('span', null, 'Loading…'));
  td.append(thumb);
  return td;
}

function bindMusicArtworkCells() {
  if (musicArtworkObserver) musicArtworkObserver.disconnect();
  musicArtworkObserver = null;
  const cells = [...document.querySelectorAll('.music-art-thumb[data-artwork-source]')];
  if (!cells.length) return;
  const load = (cell) => { void loadMusicArtwork(cell); };
  if (!('IntersectionObserver' in window)) {
    cells.forEach(load);
    return;
  }
  musicArtworkObserver = new IntersectionObserver((entries, observer) => {
    entries.filter((entry) => entry.isIntersecting).forEach((entry) => {
      observer.unobserve(entry.target);
      load(entry.target);
    });
  }, { rootMargin: '160px' });
  cells.forEach((cell) => musicArtworkObserver.observe(cell));
}

async function loadMusicArtwork(thumb) {
  if (!thumb.isConnected || musicArtworkLoading.has(thumb)) return;
  const source = thumb.dataset.artworkSource;
  const key = thumb.dataset.artworkKey;
  const cacheKey = source + ':' + key;
  musicArtworkLoading.add(thumb);
  try {
    let preview = musicArtworkCache.get(cacheKey);
    if (!preview) {
      const forceRefresh = !musicArtworkRefreshPending[source].has(key);
      musicArtworkRefreshPending[source].add(key);
      preview = await core.invoke(
        source === 'phone' ? 'phone_artwork' : 'local_artwork',
        source === 'phone'
          ? { path: key, forceRefresh }
          : { path: key, dir: musicFolder, forceRefresh }
      );
    }
    musicArtworkCache.set(cacheKey, preview);
    if (!thumb.isConnected) return;
    const img = document.createElement('img');
    img.alt = thumb.dataset.artworkTitle + ' artwork';
    img.loading = 'lazy';
    img.decoding = 'async';
    img.style.opacity = '0';
    // Attach the image before assigning src. WebKit may not start loading a
    // detached image, which would leave the cell showing “Loading…” forever.
    thumb.textContent = '';
    thumb.append(img);
    img.onload = () => {
      img.style.opacity = '1';
      thumb.classList.remove('loading', 'failed');
    };
    img.onerror = () => {
      img.remove();
      thumb.textContent = 'Unavailable';
      thumb.classList.remove('loading');
      thumb.classList.add('failed');
      thumb.title = 'Artwork could not be loaded.';
    };
    // Prefer the self-contained preview returned by Rust. The cache path is
    // retained as a fallback for older packaged backends during an upgrade.
    img.src = preview.dataUrl || core.convertFileSrc(preview.path);
  } catch (error) {
    if (!thumb.isConnected) return;
    thumb.textContent = 'Unavailable';
    thumb.classList.remove('loading');
    thumb.classList.add('failed');
    thumb.title = String(error);
  } finally {
    musicArtworkLoading.delete(thumb);
  }
}

$('phone-artwork-view').onclick = () => setMusicView('phone', 'artwork');
$('phone-details-view').onclick = () => setMusicView('phone', 'details');
$('local-artwork-view').onclick = () => setMusicView('local', 'artwork');
$('local-details-view').onclick = () => setMusicView('local', 'details');

/* ---------- phone library ---------- */

async function refreshPhone() {
  if (phoneRefreshInProgress) return;
  phoneRefreshInProgress = true;
  markMusicArtworkRefresh('phone');
  try {
    const tsv = await core.invoke('music_list_tsv');
    phoneTracks = stdoutOnly(tsv).trim().split('\n').filter(Boolean).map((l) => {
      const [pid, artist, title, album, genre, cloud, pls, artworkPath] = l.split('\t');
      return { pid, artist, title, album, genre, cloud: cloud === '1', plists: pls ? pls.split('\u{1}') : [], artworkPath: artworkPath || '' };
    });
    phoneSel.clear();
    phoneLoaded = true;
    renderPhone();
    await refreshPlaylists();
  } finally {
    phoneRefreshInProgress = false;
  }
}

async function refreshPlaylists() {
  const tsv = await core.invoke('playlists_list');
  playlists = stdoutOnly(tsv).trim().split('\n').filter(Boolean).map((l) => {
    const [pid, name, count] = l.split('\t');
    return { pid: Number(pid), name, count: Number(count) || 0 };
  });
  if (phoneView && !playlists.some((p) => p.name === phoneView)) {
    phoneView = null; // playlist was removed or renamed elsewhere
  }
  syncPlaylistSelectors();
  renderPlistNav();
  renderPhone();
}

function plRow(label, count, on, onclick, ondelete, onrename) {
  const row = el('div', 'pl-row' + (on ? ' on' : ''));
  const main = el('button', 'pl-main');
  main.type = 'button';
  main.append(el('span', 'pl-name', label));
  main.append(el('span', 'pl-count', String(count)));
  main.onclick = onclick;
  row.append(main);
  if (onrename) {
    const edit = el('button', 'pl-edit');
    edit.type = 'button';
    edit.title = `Rename playlist "${label}"`;
    edit.setAttribute('aria-label', `Rename playlist "${label}"`);
    const icon = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    icon.setAttribute('aria-hidden', 'true');
    const use = document.createElementNS('http://www.w3.org/2000/svg', 'use');
    use.setAttribute('href', 'icons.svg#icon-edit');
    icon.append(use);
    edit.append(icon);
    edit.onclick = (event) => {
      event.stopPropagation();
      onrename(event.currentTarget);
    };
    row.append(edit);
  }
  if (ondelete) {
    const x = el('button', 'pl-x', '×');
    x.type = 'button';
    x.title = `Delete playlist "${label}"`;
    x.onclick = (event) => ondelete(event.currentTarget);
    row.append(x);
  }
  return row;
}

function genreFilterButton(value, onclick) {
  const button = el('button', 'genre-filter', value);
  button.type = 'button';
  button.title = `Show all ${value} songs and select them`;
  button.onclick = (event) => {
    event.stopPropagation();
    onclick(value);
  };
  return button;
}

async function deletePlaylist(name, button) {
  if (!await themedConfirm(`Delete playlist "${name}"?\nThe songs stay on the phone and in other playlists.`, {
    title: 'Delete playlist', confirmLabel: 'Delete', kind: 'error',
  })) return;
  const busyToken = beginBusyAction(button, 'Deleting playlist', 'Deleting…');
  if (!busyToken) return;
  try {
    const out = await core.invoke('playlist_delete', { name });
    log($('mu-out'), out);
    toast(`Playlist "${name}" deleted — the songs stay on the phone.`);
    if (phoneView === name) phoneView = null;
    await refreshPhone();
  } catch (e) {
    await themedAlert(String(e), { title: 'Could not delete playlist', kind: 'error' });
  } finally {
    endBusyAction(busyToken);
  }
}

async function renamePlaylist(oldName, button) {
  const newName = await askPlaylistName({
    title: 'Rename playlist',
    action: 'Rename',
    initialValue: oldName,
  });
  if (!newName || newName === oldName) return;
  await busy(button, async () => {
    const out = await core.invoke('playlist_rename', { oldName, newName });
    if (phoneView === oldName) phoneView = newName;
    log($('mu-out'), out);
    toast(`Renamed playlist “${oldName}” to “${newName}”.`);
    await refreshPhone();
  }, { label: 'Renaming playlist' });
}

function renderPlistNav() {
  const nav = $('plist-nav');
  nav.textContent = '';
  if (!playlists.length) {
    nav.append(el('span', 'hint', 'no playlists yet — press + New'));
  }
  nav.append(plRow('All songs', phoneTracks.length, phoneView === null, () => {
    phoneView = null;
    phoneGenreFilter = null;
    phoneSel.clear();
    renderPlistNav();
    renderPhone();
  }));
  playlists.forEach((p) => {
    const row = plRow(p.name, p.count, phoneView === p.name, () => {
      phoneView = p.name;
      phoneGenreFilter = null;
      phoneSel.clear();
      renderPlistNav();
      renderPhone();
    }, (button) => deletePlaylist(p.name, button), (button) => renamePlaylist(p.name, button));
    row.dataset.pl = p.name; // drop target for playlist-drag.js
    nav.append(row);
  });
  const newDrop = el('div', 'pl-new-drop');
  newDrop.setAttribute('data-pl-new', '');
  newDrop.textContent = '＋ drop to create a playlist';
  nav.append(newDrop);
}

function visibleTracks() {
  const tracks = phoneView === null
    ? phoneTracks
    : phoneTracks.filter((t) => t.plists.includes(phoneView));
  const query = phoneSearch.trim().toLocaleLowerCase();
  const searched = query
    ? tracks.filter((track) => [track.title, track.artist, track.album, track.genre]
      .some((value) => String(value || '').toLocaleLowerCase().includes(query)))
    : tracks;
  return phoneGenreFilter
    ? searched.filter((track) => track.genre === phoneGenreFilter)
    : searched;
}

function setPhoneGenreFilter(genre) {
  phoneGenreFilter = genre || null;
  phoneSel.clear();
  visibleTracks().forEach((track) => phoneSel.add(track.pid));
  renderPhone();
  if (phoneGenreFilter) toast(`Showing and selecting all ${phoneGenreFilter} songs.`);
}

function renderPhone() {
  const viewTitle = phoneView === null ? 'All songs' : phoneView;
  $('phone-title').textContent = viewTitle;
  $('phone-subtitle').textContent = phoneView === null
    ? 'Keep the playlist context beside the song you are managing.'
    : `Songs in “${viewTitle}” · playback stays visible above the list.`;
  const genreClear = $('phone-genre-clear');
  genreClear.hidden = !phoneGenreFilter;
  genreClear.textContent = phoneGenreFilter ? `Genre: ${phoneGenreFilter} ×` : '';
  const visible = visibleTracks().slice().sort(comparePhoneTracks);
  const body = $('phone-rows');
  body.textContent = '';
  if (!phoneTracks.length) {
    const tr = el('tr');
    const td = el('td', 'hint', 'no music in the phone library');
    td.colSpan = 9;
    tr.append(td);
    body.append(tr);
  } else if (!visible.length) {
    const tr = el('tr');
    const message = phoneSearch
      ? `no songs match “${phoneSearch}”`
      : `no songs in "${phoneView}" yet — go to All songs, tick some, then Add to playlist`;
    const td = el('td', 'hint', message);
    td.colSpan = 9;
    tr.append(td);
    body.append(tr);
  } else {
    visible.forEach((t, i) => {
      const tr = el('tr');
      tr.dataset.pid = t.pid;
      tr.draggable = true;
      const cb = el('input');
      cb.type = 'checkbox';
      cb.checked = phoneSel.has(t.pid);
      const checkTd = el('td', 'c-check');
      checkTd.append(cb);
      const playTd = el('td', 'c-play');
      const isCurrent = currentPhoneTrack?.pid === t.pid;
      const isLoading = audioLoadInProgress && isCurrent;
      if (isCurrent) tr.classList.add('track-playing');
      const play = el('button', 'ghost player-button', isLoading
        ? 'Loading…' : (isCurrent && !$('local-audio').paused ? 'Pause' : 'Play'));
      play.type = 'button';
      play.disabled = t.cloud || audioLoadInProgress;
      play.title = t.cloud ? 'This track is cloud-only and has no downloadable audio.' : `Play ${t.title}`;
      play.onclick = (event) => {
        event.stopPropagation();
        if (audioLoadInProgress || t.cloud) return;
        if (currentPhoneTrack?.pid === t.pid && !$('local-audio').paused) {
          $('local-audio').pause();
        } else {
          playPhoneTrack(t);
        }
      };
      playTd.append(play);
      const titleTd = el('td', null, t.title);
      if (t.cloud) titleTd.append(' ', el('span', 'badge', 'cloud'));
      const genreTd = el('td', 'c-genre');
      genreTd.append(t.genre ? genreFilterButton(t.genre, setPhoneGenreFilter) : el('span', 'hint', '—'));
      const plTd = el('td', 'c-pl');
      const playlistButton = el('button', 'playlist-picker', t.plists.length
        ? t.plists.join(', ')
        : 'Choose playlist');
      playlistButton.type = 'button';
      playlistButton.title = t.plists.length
        ? `Edit playlists for ${t.title}`
        : `Choose a playlist for ${t.title}`;
      playlistButton.onclick = (event) => {
        event.stopPropagation();
        openTrackPlaylistMenu(playlistButton, t);
      };
      plTd.append(playlistButton);
      tr.append(
        checkTd,
        el('td', 'c-num', String(i + 1)),
        playTd,
        titleTd,
        el('td', null, t.artist),
        el('td', 'c-alb', t.album),
        genreTd,
        plTd,
        musicArtworkCell(t, 'phone')
      );
      body.append(tr);
    });
  }
  $('phone-count').textContent = `${visible.length} song(s)`;
  phoneSelInfo();
  syncPhoneSortHeaders();
  updateMusicViewControls('phone');
  bindMusicArtworkCells();
}

function phoneSortValue(track, key) {
  if (key === 'artist') return track.artist;
  if (key === 'album') return track.album;
  if (key === 'genre') return track.genre;
  if (key === 'playlists') return track.plists.join('\u{1}');
  return track.title;
}

function comparePhoneTracks(a, b) {
  const order = String(phoneSortValue(a, phoneSortKey) || '').localeCompare(
    String(phoneSortValue(b, phoneSortKey) || ''),
    undefined,
    { numeric: true, sensitivity: 'base' }
  ) || `${a.title}\u{1}${a.artist}\u{1}${a.pid}`.localeCompare(
    `${b.title}\u{1}${b.artist}\u{1}${b.pid}`,
    undefined,
    { numeric: true, sensitivity: 'base' }
  );
  return phoneSortDirection === 'asc' ? order : -order;
}

function syncPhoneSortHeaders() {
  const labels = { title: 'Song', artist: 'Artist', album: 'Album', genre: 'Genre', playlists: 'In playlists' };
  document.querySelectorAll('th[data-phone-sort]').forEach((header) => {
    const key = header.dataset.phoneSort;
    const active = key === phoneSortKey;
    const ascending = phoneSortDirection === 'asc';
    const indicator = header.querySelector('.sort-indicator');
    header.setAttribute('aria-sort', active ? (ascending ? 'ascending' : 'descending') : 'none');
    indicator.textContent = active ? (ascending ? '▲' : '▼') : '';
    const action = active && ascending ? 'descending' : 'ascending';
    header.querySelector('.th-sort').setAttribute('aria-label', `Sort by ${labels[key]} ${action}`);
  });
}

function phoneSelInfo() {
  const selected = phoneSel.size;
  $('phone-sel').textContent = selected ? `${selected} ticked` : 'no selection';
  $('phone-selection-hint').textContent = selected
    ? `${selected} song${selected === 1 ? '' : 's'} selected · use an action above.`
    : 'Select a song to enable the actions in the top-right.';
  setCheckStates(visibleTracks().length, selected, $('phone-all'));
  const btn = $('phone-add');
  const inPl = phoneView !== null;
  btn.className = inPl ? 'danger' : 'act';
  btn.textContent = inPl
    ? (selected ? `Remove ${selected} from "${phoneView}"` : `Remove from "${phoneView}"`)
    : (selected ? `Add ${selected} to playlist ▾` : 'Add to playlist ▾');
  const selectionHint = 'Select one or more songs first.';
  btn.disabled = !selected;
  btn.title = selected ? (inPl ? `Remove selected songs from ${phoneView}` : 'Add selected songs to a playlist') : selectionHint;
  $('phone-save').disabled = !selected;
  $('phone-save').title = selected ? 'Save the selected songs to your computer' : selectionHint;
  $('phone-remove').disabled = !selected;
  $('phone-remove').title = selected ? 'Delete the selected songs from the phone' : selectionHint;
}

phoneSelInfo();

async function removeFromPlaylist(pid, name, title, button) {
  if (!await themedConfirm(`Remove "${title}" from "${name}"?\nThe file stays on the phone and in other playlists.`, {
    title: 'Remove from playlist', confirmLabel: 'Remove', kind: 'error',
  })) return;
  const busyToken = beginBusyAction(button, 'Removing song from playlist', 'Removing…');
  if (!busyToken) return;
  try {
    const out = await core.invoke('playlist_remove_pids', { name, pids: [pid] });
    log($('mu-out'), out);
    toast(`Removed "${title}" from "${name}".`);
    await refreshPhone();
  } catch (e) {
    await themedAlert(String(e), { title: 'Could not remove song', kind: 'error' });
  } finally {
    endBusyAction(busyToken);
  }
}

/* ---------- add-to-playlist dropdown ---------- */

let menuCloser = null;

function closeMenus() {
  document.querySelectorAll('.menu').forEach((m) => m.remove());
  if (menuCloser) {
    document.removeEventListener('mousedown', menuCloser);
    menuCloser = null;
  }
}

function openPlaylistMenu(anchor, onPick) {
  closeMenus();
  const menu = el('div', 'menu');
  if (!playlists.length) {
    menu.append(el('div', 'mhint', 'no playlists yet'));
  }
  playlists.forEach((p) => {
    const mi = el('button', 'mi');
    mi.type = 'button';
    mi.append(el('span', null, p.name));
    mi.append(el('span', 'mcount', String(p.count)));
    mi.onclick = () => { closeMenus(); onPick(p.name); };
    menu.append(mi);
  });
  const miNew = el('button', 'mi new', '+ New playlist…');
  miNew.type = 'button';
  miNew.onclick = async () => {
    closeMenus();
    const name = await askPlaylistName();
    if (name) onPick(name);
  };
  menu.append(el('div', 'msep'));
  menu.append(miNew);
  document.body.append(menu);
  const r = anchor.getBoundingClientRect();
  menu.style.left = Math.max(8, Math.min(r.left, window.innerWidth - menu.offsetWidth - 12)) + 'px';
  menu.style.top = (r.bottom + 6) + 'px';
  menuCloser = (ev) => { if (!menu.contains(ev.target)) closeMenus(); };
  document.addEventListener('mousedown', menuCloser);
}

function menuCheckIcon(checked) {
  const icon = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  icon.classList.add('menu-check');
  icon.setAttribute('aria-hidden', 'true');
  if (checked) {
    const use = document.createElementNS('http://www.w3.org/2000/svg', 'use');
    use.setAttribute('href', 'icons.svg#icon-check');
    icon.append(use);
  }
  return icon;
}

function openTrackPlaylistMenu(anchor, track) {
  closeMenus();
  const menu = el('div', 'menu playlist-menu');
  menu.append(el('div', 'mhint', `Playlists for ${track.title}`));
  playlists.forEach((playlist) => {
    const selected = track.plists.includes(playlist.name);
    const item = el('button', 'mi');
    item.type = 'button';
    item.setAttribute('aria-pressed', String(selected));
    item.append(menuCheckIcon(selected), el('span', null, playlist.name), el('span', 'mcount', String(playlist.count)));
    item.onclick = () => {
      closeMenus();
      void busy(anchor, async () => {
        const command = selected ? 'playlist_remove_pids' : 'playlist_pids';
        const out = await core.invoke(command, { name: playlist.name, pids: [track.pid] });
        log($('mu-out'), out);
        toast(selected
          ? `Removed “${track.title}” from “${playlist.name}”.`
          : `Added “${track.title}” to “${playlist.name}”.`);
        await refreshPhone();
      }, { label: selected ? 'Removing from playlist' : 'Adding to playlist' });
    };
    menu.append(item);
  });
  if (!playlists.length) menu.append(el('div', 'mhint', 'No playlists yet — create one below.'));
  const newItem = el('button', 'mi new');
  newItem.type = 'button';
  newItem.append(el('span', 'menu-check'), el('span', null, '+ Create playlist and add song'));
  newItem.onclick = async () => {
    closeMenus();
    const name = await askPlaylistName();
    if (!name) return;
    await busy(anchor, async () => {
      const out = await core.invoke('playlist_pids', { name, pids: [track.pid] });
      log($('mu-out'), out);
      toast(`Created “${name}” and added “${track.title}”.`);
      await refreshPhone();
    }, { label: 'Creating playlist' });
  };
  menu.append(el('div', 'msep'), newItem);
  document.body.append(menu);
  const r = anchor.getBoundingClientRect();
  menu.style.left = Math.max(8, Math.min(r.left, window.innerWidth - menu.offsetWidth - 12)) + 'px';
  menu.style.top = (r.bottom + 6) + 'px';
  menuCloser = (ev) => { if (!menu.contains(ev.target)) closeMenus(); };
  document.addEventListener('mousedown', menuCloser);
}

/* ---------- playlist-name dialog ---------- */

let dialogCancel = null;

function closeDialog() {
  if (dialogCancel) dialogCancel();
}

function askPlaylistName(options = {}) {
  const title = options.title || 'New playlist';
  const action = options.action || 'Create';
  const initialValue = options.initialValue || '';
  return new Promise((resolve) => {
    closeDialog();
    const back = el('div', 'dlg-back');
    const card = el('div', 'dlg');
    const input = el('input');
    input.type = 'text';
    input.placeholder = 'Playlist name';
    input.maxLength = 80;
    const cancel = el('button', 'ghost', 'Cancel');
    cancel.type = 'button';
    const create = el('button', 'act', action);
    create.type = 'button';
    const rowEl = el('div', 'row dlg-row');
    rowEl.append(cancel, create);
    card.append(el('h2', null, title), input, rowEl);
    back.append(card);
    const done = (val) => {
      back.remove();
      document.removeEventListener('keydown', onKey);
      dialogCancel = null;
      resolve(val);
    };
    const onKey = (e) => {
      if (e.key === 'Escape') done(null);
      else if (e.key === 'Enter') done(input.value.trim() || null);
    };
    cancel.onclick = () => done(null);
    create.onclick = () => done(input.value.trim() || null);
    back.onmousedown = (e) => { if (e.target === back) done(null); };
    document.addEventListener('keydown', onKey);
    dialogCancel = () => done(null);
    document.body.append(back);
    input.value = initialValue;
    input.focus();
    input.select();
  });
}

const NEW_PLAYLIST_VALUE = '__new__';
const playlistPromptPromises = new WeakMap();

function playlistSelects() {
  return [...document.querySelectorAll('#playlist')];
}

function addPlaylistOption(select, name) {
  if (!name || [...select.options].some((option) => option.value === name)) return;
  const option = document.createElement('option');
  option.value = name;
  option.textContent = name;
  select.insertBefore(option, select.querySelector('option[value="__new__"]'));
}

function syncPlaylistSelectors() {
  playlistSelects().forEach((select) => {
    const selected = select.value;
    select.textContent = '';
    const none = document.createElement('option');
    none.value = '';
    none.textContent = 'No playlist';
    select.append(none);
    playlists.forEach((playlist) => addPlaylistOption(select, playlist.name));
    const create = document.createElement('option');
    create.value = NEW_PLAYLIST_VALUE;
    create.textContent = '+ Create new playlist…';
    select.append(create);
    if (selected && selected !== NEW_PLAYLIST_VALUE && ![...select.options].some((option) => option.value === selected)) {
      addPlaylistOption(select, selected);
    }
    select.value = selected && selected !== NEW_PLAYLIST_VALUE ? selected : '';
  });
}

async function resolvePlaylistSelection(select) {
  if (!select || select.value !== NEW_PLAYLIST_VALUE) return select?.value || null;
  const existingPrompt = playlistPromptPromises.get(select);
  if (existingPrompt) return existingPrompt;
  const prompt = (async () => {
    const name = await askPlaylistName();
    if (!name) {
      select.value = '';
      return null;
    }
    addPlaylistOption(select, name);
    select.value = name;
    return name;
  })();
  playlistPromptPromises.set(select, prompt);
  try {
    return await prompt;
  } finally {
    playlistPromptPromises.delete(select);
  }
}

playlistSelects().forEach((select) => {
  select.onchange = () => {
    if (select.value === NEW_PLAYLIST_VALUE) void resolvePlaylistSelection(select);
  };
});
syncPlaylistSelectors();

/* ---------- phone actions ---------- */

$('phone-song-search').oninput = (event) => {
  phoneSearch = event.currentTarget.value;
  phoneSel.clear();
  renderPhone();
};

$('phone-rows').addEventListener('change', (e) => {
  if (e.target.type !== 'checkbox') return;
  const pid = e.target.closest('tr').dataset.pid;
  if (e.target.checked) phoneSel.add(pid); else phoneSel.delete(pid);
  phoneSelInfo();
});

$('phone-all').onchange = () => {
  phoneSel.clear();
  if ($('phone-all').checked) visibleTracks().forEach((t) => phoneSel.add(t.pid));
  renderPhone();
};

document.querySelectorAll('th[data-phone-sort]').forEach((header) => {
  header.querySelector('.th-sort').onclick = () => {
    const key = header.dataset.phoneSort;
    if (phoneSortKey === key) {
      phoneSortDirection = phoneSortDirection === 'asc' ? 'desc' : 'asc';
    } else {
      phoneSortKey = key;
      phoneSortDirection = 'asc';
    }
    renderPhone();
  };
});

syncPhoneSortHeaders();

$('phone-refresh').onclick = () => busy($('phone-refresh'), refreshPhone);
$('phone-genre-clear').onclick = () => setPhoneGenreFilter(null);

$('phone-add').onclick = async () => {
  const pids = [...phoneSel];
  if (!pids.length) return;
  if (phoneView !== null) {
    if (!await themedConfirm(`Remove ${pids.length} song(s) from "${phoneView}"? Files stay on the phone.`, {
      title: 'Remove songs from playlist', confirmLabel: 'Remove', kind: 'error',
    })) return;
    busy($('phone-add'), async () => {
      const out = await core.invoke('playlist_remove_pids', { name: phoneView, pids });
      log($('mu-out'), out);
      toast(`Removed ${pids.length} song(s) from "${phoneView}" — the files stay on the phone.`);
      await refreshPhone();
    }, { label: 'Removing songs from playlist' }).then(() => phoneSelInfo());
    return;
  }
  openPlaylistMenu($('phone-add'), async (name) => {
    await busy($('phone-add'), async () => {
      const out = await core.invoke('playlist_pids', { name, pids });
      log($('mu-out'), out + `\nAdded to "${name}" — open Music on the phone (no reboot needed).`);
      toast(`Added ${pids.length} song(s) to "${name}".`);
      await refreshPhone();
    }, { label: 'Adding songs to playlist' });
    phoneSelInfo();
  });
};

$('plist-new').onclick = async () => {
  const button = $('plist-new');
  const busyToken = beginBusyAction(button, 'Creating playlist', 'Waiting for name…');
  if (!busyToken) return;
  let name = null;
  try {
    name = await askPlaylistName();
    if (!name) return;
    button.textContent = '';
    button.append(el('span', 'spin'), 'Creating…');
    await core.invoke('playlist_create', { name });
    phoneView = name;
    await refreshPhone();
    log($('mu-out'), `Playlist "${name}" created — go to All songs, tick songs and press "Add to playlist".`);
    toast(`Playlist "${name}" created.`);
  } catch (e) {
    await themedAlert(String(e), { title: 'Could not create playlist', kind: 'error' });
  } finally {
    endBusyAction(busyToken);
  }
};

$('phone-save').onclick = () => busy($('phone-save'), async () => {
  const pids = [...phoneSel];
  if (!pids.length) { await themedAlert('Select one or more tracks first.', { title: 'Nothing selected' }); return; }
  const dir = await pickFolder('Save selected tracks to…');
  if (!dir) return;
  const out = await core.invoke('export_pids', { pids, outDir: dir });
  log($('mu-out'), out);
  toast(`Saved ${pids.length} track(s) to ${dir}.`);
});

$('phone-remove').onclick = async () => {
  await busy($('phone-remove'), async () => {
  const pids = [...phoneSel];
  if (!pids.length) { await themedAlert('Select one or more tracks first.', { title: 'Nothing selected' }); return; }
  if (!await themedConfirm(`Remove ${pids.length} track(s) from the phone?`, {
    title: 'Remove tracks from iPhone', confirmLabel: 'Remove', kind: 'error',
  })) return;
  setProgress(0, pids.length, 'Removing');
  try {
    await core.invoke('remove_pids', { pids });
    await refreshPhone();
    log($('mu-out'), `Successfully removed ${pids.length} track(s) from the phone.`);
    toast(`Successfully removed ${pids.length} track(s) from the phone.`);
  } finally {
    endProgress();
  }
  }, { label: 'Deleting songs from phone' });
  phoneSelInfo();
};

/* ---------- local library ---------- */

async function refreshLocal() {
  if (!musicFolder) {
    log($('local-out'), 'No music folder set — choose one in Settings first.', true);
    return;
  }
  markMusicArtworkRefresh('local');
  const tsv = await core.invoke('local_list', { dir: musicFolder });
  localTracks = stdoutOnly(tsv).trim().split('\n').filter(Boolean).map((l) => {
    const [path, artist, title, album, genre, artwork] = l.split('\t');
    return { path, artist, title, album, genre, artwork: artwork || 'missing' };
  });
  const summary = String(tsv).split('\n[stderr]\n')[1] || '';
  if (summary) log($('local-out'), summary.trim());
  if (currentLocalTrack && !localTracks.some((t) => t.path === currentLocalTrack.path)) {
    clearLocalPlayer();
  }
  localSel.clear();
  renderLocal();
}

function visibleLocalTracks() {
  return localGenreFilter
    ? localTracks.filter((track) => track.genre === localGenreFilter)
    : localTracks;
}

function setLocalGenreFilter(genre) {
  localGenreFilter = genre || null;
  localSel.clear();
  visibleLocalTracks().forEach((track) => localSel.add(track.path));
  renderLocal();
  if (localGenreFilter) toast(`Showing and selecting all ${localGenreFilter} files.`);
}

function renderLocal() {
  const body = $('local-rows');
  const visible = visibleLocalTracks();
  const genreClear = $('local-genre-clear');
  genreClear.hidden = !localGenreFilter;
  genreClear.textContent = localGenreFilter ? `Genre: ${localGenreFilter} ×` : '';
  body.textContent = '';
  if (!visible.length) {
    const tr = el('tr');
    const td = el('td', 'hint', localGenreFilter ? `no local files tagged "${localGenreFilter}"` : 'no audio files in the music folder');
    td.colSpan = 8;
    tr.append(td);
    body.append(tr);
  } else {
    visible.sort(compareLocalTracks);
    visible.forEach((t, i) => {
      const tr = el('tr');
      tr.dataset.path = t.path;
      const cb = el('input');
      cb.type = 'checkbox';
      cb.checked = localSel.has(t.path);
      const checkTd = el('td', 'c-check');
      checkTd.append(cb);
      const playTd = el('td', 'c-play');
      const isCurrent = currentLocalTrack?.path === t.path;
      const isLoading = audioLoadInProgress && isCurrent;
      if (isCurrent) tr.classList.add('track-playing');
      const play = el('button', 'ghost player-button', isLoading
        ? 'Loading…' : (isCurrent && !$('local-audio').paused ? 'Pause' : 'Play'));
      play.type = 'button';
      play.disabled = audioLoadInProgress;
      play.title = isLoading ? 'Loading this track…' : `Play ${t.title}`;
      play.onclick = (event) => {
        event.stopPropagation();
        if (audioLoadInProgress) return;
        if (currentLocalTrack?.path === t.path && !$('local-audio').paused) {
          $('local-audio').pause();
        } else {
          playLocalTrack(t);
        }
      };
      playTd.append(play);
      const genreTd = el('td', 'c-genre');
      genreTd.append(t.genre ? genreFilterButton(t.genre, setLocalGenreFilter) : el('span', 'hint', '—'));
      tr.append(
        checkTd,
        el('td', 'c-num', String(i + 1)),
        playTd,
        el('td', null, t.title),
        el('td', null, t.artist),
        el('td', 'c-alb', t.album),
        genreTd,
        musicArtworkCell(t, 'local')
      );
      body.append(tr);
    });
  }
  $('local-count').textContent = localGenreFilter
    ? `${visible.length} of ${localTracks.length} file(s)`
    : `${localTracks.length} file(s)`;
  const missing = localTracks.filter((t) => t.artwork !== 'present').length;
  const artworkButton = $('local-artwork-repair');
  artworkButton.disabled = artworkRepairRunning || !missing;
  artworkButton.textContent = artworkRepairRunning
    ? 'Preparing artwork…' : (missing ? `Find artwork (${missing})` : 'Artwork complete');
  artworkButton.title = artworkRepairRunning
    ? 'Artwork preparation is in progress.'
    : (missing ? `Find artwork for ${missing} local file(s)` : 'All local files have artwork.');
  localSelInfo(visible.length);
  syncLocalSortHeaders();
  updateMusicViewControls('local');
  bindMusicArtworkCells();
}

function localSortValue(track, key) {
  if (key === 'title') return track.title;
  if (key === 'album') return track.album;
  if (key === 'genre') return track.genre;
  if (key === 'artwork') return track.artwork === 'present' ? 1 : 0;
  return track.artist;
}

function compareLocalTracks(a, b) {
  const aValue = localSortValue(a, localSortKey);
  const bValue = localSortValue(b, localSortKey);
  let order = typeof aValue === 'number'
    ? aValue - bValue
    : String(aValue || '').localeCompare(String(bValue || ''), undefined, { numeric: true, sensitivity: 'base' });
  if (!order) {
    order = `${a.artist}\u{1}${a.title}\u{1}${a.path}`.localeCompare(
      `${b.artist}\u{1}${b.title}\u{1}${b.path}`,
      undefined,
      { numeric: true, sensitivity: 'base' }
    );
  }
  return localSortDirection === 'asc' ? order : -order;
}

function syncLocalSortHeaders() {
  const labels = { title: 'Song', artist: 'Artist', album: 'Album', genre: 'Genre', artwork: 'Artwork' };
  document.querySelectorAll('th[data-local-sort]').forEach((header) => {
    const key = header.dataset.localSort;
    const active = key === localSortKey;
    const ascending = localSortDirection === 'asc';
    const indicator = header.querySelector('.sort-indicator');
    header.setAttribute('aria-sort', active ? (ascending ? 'ascending' : 'descending') : 'none');
    indicator.textContent = active ? (ascending ? '▲' : '▼') : '';
    const action = active && ascending ? 'descending' : 'ascending';
    header.querySelector('.th-sort').setAttribute('aria-label', `Sort by ${labels[key]} ${action}`);
  });
}

function formatTime(seconds) {
  if (!Number.isFinite(seconds) || seconds < 0) return '0:00';
  const mins = Math.floor(seconds / 60);
  const secs = Math.floor(seconds % 60).toString().padStart(2, '0');
  return `${mins}:${secs}`;
}

function syncPlayerControls() {
  const audio = $('local-audio');
  $('player-toggle').textContent = audio.paused ? 'Play' : 'Pause';
  $('player-toggle').setAttribute('aria-label', audio.paused ? 'Play track' : 'Pause track');
  $('player-seek').max = Number.isFinite(audio.duration) ? audio.duration : 0;
  $('player-seek').value = audio.currentTime || 0;
  $('player-time').textContent = `${formatTime(audio.currentTime)} / ${formatTime(audio.duration)}`;
}

function clearLocalPlayer() {
  stopAudioPlayback();
  currentLocalTrack = null;
  currentPhoneTrack = null;
  $('local-player').hidden = true;
  $('player-source').textContent = 'Now playing';
  $('player-add').textContent = 'Add to phone';
  $('player-add').title = 'Add the current track to the phone';
  $('player-add').hidden = false;
  $('player-trash').hidden = false;
  syncPlayerControls();
}

function releaseLocalAudioUrl() {
  if (localAudioUrl) {
    URL.revokeObjectURL(localAudioUrl);
    localAudioUrl = null;
  }
}

function releasePhoneAudioPath() {
  if (!phoneAudioPath) return;
  const path = phoneAudioPath;
  phoneAudioPath = null;
  void core.invoke('phone_audio_cleanup', { path }).catch(() => {});
}

function stopAudioPlayback() {
  const audio = $('local-audio');
  audio.pause();
  audio.removeAttribute('src');
  audio.load();
  releaseLocalAudioUrl();
  releasePhoneAudioPath();
}

function invokeWithTimeout(command, args, timeoutMs, label) {
  let timer;
  const timeout = new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error(`${label} timed out`)), timeoutMs);
  });
  return Promise.race([core.invoke(command, args), timeout])
    .finally(() => clearTimeout(timer));
}

async function loadPhoneAudioSource(audio, path, mimeType, token) {
  const sources = [
    `file://${encodeURI(path)}`,
    core.convertFileSrc(path),
  ];
  let lastError;
  for (const source of sources) {
    try {
      await loadAudioSource(audio, source, token);
      return;
    } catch (error) {
      lastError = error;
      if (token !== audioSourceToken) return;
    }
  }
  const bytes = await invokeWithTimeout(
    'phone_audio_bytes',
    { path },
    60000,
    'Reading phone audio'
  );
  if (token !== audioSourceToken) return;
  localAudioUrl = URL.createObjectURL(new Blob([new Uint8Array(bytes)], { type: mimeType }));
  try {
    await loadAudioSource(audio, localAudioUrl, token);
  } catch (blobError) {
    throw blobError || lastError;
  }
}

function setPlayerLoading(loading) {
  const controls = [
    ...document.querySelectorAll('.player-button'),
    $('player-seek'),
  ].filter(Boolean);
  controls.forEach((control) => {
    control.disabled = loading;
    if (loading) control.setAttribute('aria-busy', 'true');
    else control.removeAttribute('aria-busy');
  });
  const toggle = $('player-toggle');
  if (loading) {
    toggle.textContent = 'Loading…';
    toggle.setAttribute('aria-label', 'Loading track');
  } else {
    syncPlayerControls();
  }
}

function audioMimeType(path) {
  const ext = path.toLowerCase().split('.').pop();
  return ({
    mp3: 'audio/mpeg',
    m4a: 'audio/mp4',
    mp4: 'audio/mp4',
    wav: 'audio/wav',
    flac: 'audio/flac',
    aac: 'audio/aac',
    ogg: 'audio/ogg',
    opus: 'audio/ogg',
  })[ext] || 'application/octet-stream';
}

function waitForAudioMetadata(audio, token) {
  return new Promise((resolve, reject) => {
    let timer;
    const finish = (fn, value) => {
      clearTimeout(timer);
      audio.removeEventListener('loadedmetadata', onMetadata);
      audio.removeEventListener('error', onError);
      fn(value);
    };
    const onMetadata = () => finish(resolve);
    const onError = () => finish(reject, new Error('media source could not be loaded'));
    if (token !== audioSourceToken) {
      reject(new Error('playback superseded'));
      return;
    }
    audio.addEventListener('loadedmetadata', onMetadata, { once: true });
    audio.addEventListener('error', onError, { once: true });
    timer = setTimeout(() => finish(reject, new Error('media source timed out')), 6000);
    if (audio.readyState >= HTMLMediaElement.HAVE_METADATA) onMetadata();
  });
}

async function loadAudioSource(audio, source, token) {
  audio.src = source;
  audio.load();
  await waitForAudioMetadata(audio, token);
  if (token !== audioSourceToken) return;
  await audio.play();
}

async function playLocalTrack(track) {
  if (!musicFolder) return;
  if (audioLoadInProgress) return;
  const audio = $('local-audio');
  const token = ++audioSourceToken;
  stopAudioPlayback();
  currentLocalTrack = track;
  currentPhoneTrack = null;
  $('local-player').hidden = false;
  $('player-source').textContent = 'Local preview';
  $('player-add').textContent = 'Add to phone';
  $('player-add').title = 'Add the current track to the phone';
  $('player-add').hidden = false;
  $('player-trash').hidden = false;
  $('player-title').textContent = [track.artist, track.title].filter(Boolean).join(' — ')
    || track.path.split('/').pop()
    || 'Local track';
  $('player-artist').textContent = '';
  audioLoadInProgress = true;
  setPlayerLoading(true);
  renderLocal();
  try {
    const playablePath = await invokeWithTimeout(
      'prepare_audio',
      { path: track.path, dir: musicFolder },
      10000,
      'Preparing audio'
    );
    try {
      await loadAudioSource(audio, core.convertFileSrc(playablePath), token);
    } catch (assetError) {
      if (token !== audioSourceToken) return;
      const bytes = await invokeWithTimeout(
        'read_audio',
        { path: track.path, dir: musicFolder },
        10000,
        'Reading audio'
      );
      const blob = new Blob([new Uint8Array(bytes)], { type: audioMimeType(track.path) });
      localAudioUrl = URL.createObjectURL(blob);
      await loadAudioSource(audio, localAudioUrl, token);
    }
  } catch (e) {
    if (token === audioSourceToken) {
      stopAudioPlayback();
      toast(`Could not play this file: ${String(e)}`, 'err');
    }
    syncPlayerControls();
  } finally {
    if (token === audioSourceToken) {
      audioLoadInProgress = false;
      setPlayerLoading(false);
      renderLocal();
      renderPhone();
    }
  }
}

async function playPhoneTrack(track) {
  if (audioLoadInProgress) return;
  const audio = $('local-audio');
  const token = ++audioSourceToken;
  stopAudioPlayback();
  currentPhoneTrack = track;
  currentLocalTrack = null;
  $('local-player').hidden = false;
  $('player-source').textContent = 'Phone preview';
  $('player-title').textContent = [track.artist, track.title].filter(Boolean).join(' — ') || 'Phone track';
  $('player-artist').textContent = '';
  $('player-add').hidden = true;
  $('player-trash').hidden = true;
  audioLoadInProgress = true;
  setPlayerLoading(true);
  renderPhone();
  try {
    const exported = await invokeWithTimeout(
      'phone_audio',
      { pid: String(track.pid) },
      30000,
      'Exporting phone audio'
    );
    if (token !== audioSourceToken) return;
    phoneAudioPath = exported.path;
    await loadPhoneAudioSource(audio, phoneAudioPath, exported.mime_type, token);
  } catch (e) {
    if (token === audioSourceToken) {
      stopAudioPlayback();
      toast(`Could not play this phone track: ${String(e)}`, 'err');
    }
    syncPlayerControls();
  } finally {
    if (token === audioSourceToken) {
      audioLoadInProgress = false;
      setPlayerLoading(false);
      renderLocal();
      renderPhone();
    }
  }
}

function playAdjacent(direction) {
  if (currentPhoneTrack) {
    const tracks = visibleTracks().slice().sort(comparePhoneTracks);
    const index = tracks.findIndex((track) => track.pid === currentPhoneTrack.pid);
    if (index < 0 || !tracks.length) return;
    playPhoneTrack(tracks[(index + direction + tracks.length) % tracks.length]);
    return;
  }
  if (!currentLocalTrack || !localTracks.length) return;
  const index = localTracks.findIndex((t) => t.path === currentLocalTrack.path);
  if (index < 0) return;
  const next = localTracks[(index + direction + localTracks.length) % localTracks.length];
  playLocalTrack(next);
}

$('local-audio').addEventListener('loadedmetadata', syncPlayerControls);
$('local-audio').addEventListener('timeupdate', syncPlayerControls);
$('local-audio').addEventListener('play', () => { syncPlayerControls(); renderLocal(); renderPhone(); });
$('local-audio').addEventListener('pause', () => { syncPlayerControls(); renderLocal(); renderPhone(); });
$('local-audio').addEventListener('ended', () => playAdjacent(1));
$('local-audio').addEventListener('error', () => {
  if (!audioLoadInProgress && $('local-audio').src) toast('The local audio file could not be played.', 'err');
});
function stopAudioForShutdown() {
  audioSourceToken += 1;
  audioLoadInProgress = false;
  stopAudioPlayback();
  currentLocalTrack = null;
  currentPhoneTrack = null;
}
window.addEventListener('beforeunload', stopAudioForShutdown);
window.addEventListener('pagehide', stopAudioForShutdown);
$('player-toggle').onclick = () => {
  const audio = $('local-audio');
  if (!currentLocalTrack && !currentPhoneTrack) return;
  if (audioLoadInProgress) return;
  if (!audio.src) return;
  if (audio.paused) audio.play().catch((e) => toast(String(e), 'err'));
  else audio.pause();
};
$('player-prev').onclick = () => playAdjacent(-1);
$('player-next').onclick = () => playAdjacent(1);
$('player-seek').oninput = (event) => {
  $('local-audio').currentTime = Number(event.target.value);
};
$('player-volume').oninput = (event) => {
  $('local-audio').volume = Number(event.target.value);
};
$('player-add').onclick = async () => {
  if (!currentLocalTrack) return;
  const button = $('player-add');
  try {
    const playlist = await resolvePlaylistSelection($('playlist'));
    const out = await runMusicAddWithProgress(button, [currentLocalTrack.path], playlist);
    if (!out) return;
    log($('local-out'), out + '\nDone. Open Music on the phone — no reboot needed.');
    uploadedToast(out, playlist);
    await refreshPhone();
  } catch (e) {
    toast(`Could not add the track: ${String(e)}`, 'err');
    log($('local-out'), String(e), true);
  }
};
$('player-trash').onclick = async () => {
  if (!currentLocalTrack || !musicFolder) return;
  const button = $('player-trash');
  if (Date.now() > trashArmedUntil) {
    trashArmedUntil = Date.now() + 4000;
    button.textContent = 'Click again to move to Trash';
    button.classList.add('armed');
    button.title = 'Click again within four seconds to move this file to Trash.';
    toast('Click again within four seconds to move this file to Trash.');
    clearTimeout(trashArmTimer);
    trashArmTimer = setTimeout(() => {
      if (Date.now() >= trashArmedUntil) button.textContent = 'Move local file to Trash';
      if (Date.now() >= trashArmedUntil) {
        button.classList.remove('armed');
        button.title = 'Move the current local file to Trash';
      }
    }, 4100);
    return;
  }
  clearTimeout(trashArmTimer);
  trashArmTimer = null;
  const path = currentLocalTrack.path;
  const busyToken = beginBusyAction(button, 'Moving file to Trash', 'Moving to Trash…');
  if (!busyToken) return;
  try {
    $('local-audio').pause();
    await core.invoke('trash_local', { path, dir: musicFolder });
    clearLocalPlayer();
    toast('Moved the local file to Trash.');
    await refreshLocal();
  } catch (e) {
    toast(`Could not move the file to Trash: ${String(e)}`, 'err');
  } finally {
    endBusyAction(busyToken);
    trashArmedUntil = 0;
    button.classList.remove('armed');
    button.textContent = 'Move local file to Trash';
    button.title = 'Move the current local file to Trash';
  }
};

function localSelInfo(visibleCount = visibleLocalTracks().length) {
  const selected = localSel.size;
  $('local-sel').textContent = selected ? `${selected} selected` : 'no selection';
  setCheckStates(visibleCount, selected, $('local-all'));
  const add = $('local-add');
  add.disabled = !selected;
  add.textContent = selected ? `Add ${selected} selected to phone` : 'Add selected to phone';
  add.title = selected ? 'Add the selected local files to the phone' : 'Select one or more local files first.';
}

localSelInfo();

$('local-rows').addEventListener('change', (e) => {
  if (e.target.type !== 'checkbox') return;
  const path = e.target.closest('tr').dataset.path;
  if (e.target.checked) localSel.add(path); else localSel.delete(path);
  localSelInfo();
});

$('local-all').onchange = () => {
  localSel.clear();
  if ($('local-all').checked) visibleLocalTracks().forEach((t) => localSel.add(t.path));
  renderLocal();
};

document.querySelectorAll('th[data-local-sort]').forEach((header) => {
  header.querySelector('.th-sort').onclick = () => {
    const key = header.dataset.localSort;
    if (localSortKey === key) {
      localSortDirection = localSortDirection === 'asc' ? 'desc' : 'asc';
    } else {
      localSortKey = key;
      localSortDirection = 'asc';
    }
    renderLocal();
  };
});

syncLocalSortHeaders();

$('local-refresh').onclick = () => busy($('local-refresh'), refreshLocal);
$('local-genre-clear').onclick = () => setLocalGenreFilter(null);

async function scanSelectedMusicFolder() {
  if (!musicFolder) return;
  busy($('local-refresh'), async () => {
    toast('Scanning the music folder for missing artwork…');
    await refreshLocal();
  });
}

window.addEventListener('music-folder-ready', scanSelectedMusicFolder);
window.addEventListener('music-folder-changed', scanSelectedMusicFolder);

function artworkStateLabel(state) {
  return { searching: 'searching', repaired: 'repaired', skipped: 'no match', failed: 'failed' }[state] || state;
}

function artworkRow(file) {
  const row = el('div', 'artwork-row');
  const name = el('div', 'artwork-file', file);
  name.title = file;
  const track = el('div', 'progress-track artwork-mini-track');
  const fill = el('div', 'progress-fill');
  track.append(fill);
  const state = el('div', 'artwork-state', 'queued');
  row.append(name, track, state);
  $('artwork-progress-list').append(row);
  return { row, fill, state };
}

function updateArtworkProgress({ done, total, file, state }) {
  $('artwork-progress').hidden = false;
  $('artwork-progress-count').textContent = `${done} of ${total}`;
  $('artwork-progress-fill').style.width = total ? `${Math.round((done / total) * 100)}%` : '0%';
  if (state !== 'queued') {
    $('artwork-progress-current').textContent = `${artworkStateLabel(state)} · ${file}`;
  }
  let item = artworkProgressRows.get(file);
  if (!item) {
    item = artworkRow(file);
    artworkProgressRows.set(file, item);
  }
  item.fill.style.width = state === 'searching' ? '42%' : (state === 'queued' ? '0%' : '100%');
  item.state.textContent = artworkStateLabel(state);
  item.state.className = `artwork-state ${state}`;
}

evt.listen('artwork-progress', (e) => updateArtworkProgress(e.payload));

function beginArtworkProgress() {
  artworkRepairRunning = true;
  artworkProgressRows.clear();
  $('artwork-progress').hidden = false;
  $('artwork-progress-count').textContent = 'starting…';
  $('artwork-progress-fill').style.width = '0%';
  $('artwork-progress-current').textContent = 'Preparing the artwork queue…';
  $('artwork-progress-list').textContent = '';
  artworkBusyToken = beginBusyAction(
    $('local-artwork-repair'),
    'Preparing artwork',
    'Preparing artwork…'
  );
}

$('local-artwork-repair').onclick = async () => {
  if (!musicFolder) return;
  const missing = localTracks.filter((t) => t.artwork !== 'present').length;
  if (!missing) return;
  beginArtworkProgress();
  try {
    const out = await core.invoke('artwork_repair', { dir: musicFolder });
    log($('local-out'), out);
    $('artwork-progress-current').textContent = 'Artwork preparation finished.';
    toast('Artwork repair finished — review the local library before syncing.');
    await refreshLocal();
  } catch (e) {
    $('artwork-progress-current').textContent = `Artwork preparation failed · ${String(e)}`;
    toast('Artwork preparation failed — see the local output.', 'err');
    log($('local-out'), String(e), true);
  } finally {
    artworkRepairRunning = false;
    endBusyAction(artworkBusyToken);
    artworkBusyToken = null;
    renderLocal();
  }
};

function musicAddFileLabel(path) {
  return String(path).split(/[\\/]/).pop() || String(path);
}

function openMusicAddProgress(files, playlist) {
  const back = el('div', 'dlg-back music-add-progress-back');
  const card = el('div', 'dlg music-add-progress-dialog');
  card.setAttribute('role', 'dialog');
  card.setAttribute('aria-modal', 'true');
  const heading = el('h2', 'music-add-progress-title', 'Adding music to iPhone');
  const phase = el('p', 'hint music-add-progress-phase', playlist
    ? `Adding ${files.length} song(s) to “${playlist}”…`
    : `Adding ${files.length} song(s) to the iPhone…`);
  const count = el('span', 'sync-count', `0 of ${files.length} songs`);
  const track = el('div', 'progress-track music-add-progress-track');
  const fill = el('div', 'progress-fill');
  track.append(fill);
  const current = el('p', 'hint music-add-progress-current', 'Preparing the transfer queue…');
  const failure = el('div', 'contact-sync-progress-failure');
  failure.hidden = true;
  const list = el('div', 'music-add-progress-list');
  const rowStates = files.map((file) => {
    const row = el('div', 'music-add-progress-row');
    const name = el('div', 'music-add-progress-name', musicAddFileLabel(file));
    name.title = file;
    row.append(
      name,
      el('div', 'music-add-progress-direction', 'Computer → iPhone'),
      el('div', 'music-add-progress-state', 'Queued'),
    );
    list.append(row);
    return { file, fileName: musicAddFileLabel(file), row, state: row.lastElementChild, done: false };
  });
  const close = el('button', 'ghost', 'Close');
  close.type = 'button';
  close.disabled = true;
  const actions = el('div', 'row dlg-row music-add-progress-actions');
  actions.append(close);
  card.append(heading, phase, count, track, current, failure, list, actions);
  back.append(card);
  document.body.append(back);
  const progress = {
    back, card, heading, phase, count, fill, current, failure, rowStates, close,
    total: files.length, done: 0, uploadDone: 0, uploadTotal: 0,
  };
  const dismiss = () => progress.back.remove();
  close.onclick = dismiss;
  back.onmousedown = (event) => {
    if (event.target === back && !close.disabled) dismiss();
  };
  return progress;
}

function updateMusicAddProgressCount(progress) {
  progress.count.textContent = `${progress.done} of ${progress.total} songs`;
  progress.fill.style.width = `${progress.total ? Math.round((progress.done / progress.total) * 100) : 100}%`;
}

function findMusicAddProgressEntry(progress, file) {
  const fileName = musicAddFileLabel(file);
  return progress.rowStates.find((item) => item.fileName === fileName && !item.done)
    || progress.rowStates.find((item) => !item.done);
}

function completeMusicAddProgressEntry(progress, item, state = 'Complete') {
  if (!item || item.done) return;
  item.done = true;
  item.row.classList.remove('active');
  item.row.classList.add(state === 'Complete' ? 'complete' : 'skipped');
  item.state.textContent = state;
  progress.done += 1;
  updateMusicAddProgressCount(progress);
}

function updateMusicAddProgress({ done, total, file }) {
  const progress = activeMusicAddProgress;
  if (!progress) return;
  progress.uploadDone = Number(done) || progress.uploadDone;
  progress.uploadTotal = Number(total) || progress.uploadTotal;
  const item = findMusicAddProgressEntry(progress, file);
  if (item) {
    item.row.classList.add('active');
    item.state.textContent = 'Transferring…';
    progress.current.textContent = `Transferred ${musicAddFileLabel(file)} · ${progress.uploadDone} of ${progress.uploadTotal} uploads`;
    completeMusicAddProgressEntry(progress, item);
  } else {
    progress.current.textContent = `Transferred ${musicAddFileLabel(file)} · ${progress.uploadDone} of ${progress.uploadTotal} uploads`;
  }
}

let activeMusicAddProgress = null;
evt.listen('add-progress', (e) => updateMusicAddProgress(e.payload));

function finishMusicAddProgress(progress, message, success = true, error = '') {
  if (!progress) return;
  if (success) {
    progress.rowStates.forEach((item) => {
      if (!item.done) completeMusicAddProgressEntry(progress, item, 'Skipped');
    });
    progress.heading.textContent = 'Music added successfully';
    progress.card.classList.add('complete');
    progress.phase.textContent = message;
    progress.current.textContent = 'All selected music has been processed.';
  } else {
    progress.heading.textContent = 'Music transfer stopped';
    progress.card.classList.add('error');
    const active = progress.rowStates.find((item) => item.row.classList.contains('active'))
      || progress.rowStates.find((item) => !item.done);
    if (active) {
      active.row.classList.remove('active');
      active.row.classList.add('error');
      active.state.textContent = 'Failed';
    }
    progress.failure.hidden = false;
    progress.failure.replaceChildren(
      el('strong', null, 'The music transfer could not be completed.'),
      el('p', null, 'Review the technical details below, then try again.'),
      el('details', 'contact-sync-progress-technical'),
    );
    const technical = progress.failure.lastElementChild;
    technical.append(el('summary', null, 'Technical details'), el('pre', null, String(error || message).slice(0, 4000)));
    progress.phase.textContent = 'No further music will be transferred.';
    progress.current.textContent = 'The transfer stopped before all selected files were processed.';
  }
  progress.close.disabled = false;
  progress.close.focus();
}

async function runMusicAddWithProgress(button, files, playlist) {
  const busyToken = beginBusyAction(button, 'Adding music to phone', 'Adding music…');
  if (!busyToken) return null;
  const progress = openMusicAddProgress(files, playlist);
  activeMusicAddProgress = progress;
  try {
    const out = await core.invoke('add_music', { files, playlist });
    finishMusicAddProgress(progress, playlist
      ? `Finished adding the selected music to “${playlist}”.`
      : 'Finished adding the selected music to the iPhone.');
    return out;
  } catch (error) {
    finishMusicAddProgress(progress, '', false, String(error));
    throw error;
  } finally {
    if (activeMusicAddProgress === progress) activeMusicAddProgress = null;
    endBusyAction(busyToken);
  }
}

function uploadedToast(out, playlist) {
  const text = stdoutOnly(out);
  const uploaded = Number((text.match(/new uploads: (\d+)/) || [])[1] || 0);
  const linked = Number((text.match(/existing tracks to link to playlist .*?: (\d+)/) || [])[1] || 0);
  const alreadyLinked = Number((text.match(/already in playlist .*?: (\d+)/) || [])[1] || 0);
  const alreadyOnPhone = Number((text.match(/already on phone \(not uploaded again\): (\d+)/) || [])[1] || 0);
  const duplicateSelection = Number((text.match(/duplicate selections skipped: (\d+)/) || [])[1] || 0);
  const where = playlist ? ` to "${playlist}"` : '';
  const parts = [];
  if (uploaded) parts.push(`${uploaded} new song(s) uploaded`);
  if (linked) parts.push(`${linked} existing song(s) linked`);
  if (alreadyLinked) parts.push(`${alreadyLinked} already linked`);
  if (!playlist && alreadyOnPhone) parts.push(`${alreadyOnPhone} already on the phone`);
  if (duplicateSelection) parts.push(`${duplicateSelection} duplicate selection(s) skipped`);
  toast(parts.length
    ? `Reconciled: ${parts.join(', ')}${where}.`
    : `Nothing new to add${where}; the selection is already on the phone.`);
}

$('local-add').onclick = async () => {
  const files = [...localSel];
  if (!files.length) { await themedAlert('Select one or more files first.', { title: 'Nothing selected' }); return; }
  const playlist = await resolvePlaylistSelection($('playlist'));
  try {
    const out = await runMusicAddWithProgress($('local-add'), files, playlist);
    if (!out) return;
    log($('local-out'), out + '\nDone. Open Music on the phone — no reboot needed.');
    uploadedToast(out, playlist);
    await refreshPhone();
  } catch (error) {
    log($('local-out'), String(error), true);
    toast(`Could not add music: ${String(error)}`, 'err');
  } finally {
    endProgress();
  }
};

$('browse-files').onclick = () => busy($('browse-files'), async () => {
  const files = await core.invoke('pick_files');
  if (!files || !files.length) return;
  pickedFiles = files;
  $('picked').textContent = pickedFiles.join('\n');
});

$('browse-dir').onclick = () => busy($('browse-dir'), async () => {
  const dir = await pickFolder('Choose a music folder to add');
  if (!dir) return;
  pickedFiles = [dir];
  $('picked').textContent = dir;
});

$('add-btn').onclick = async () => {
  if (!pickedFiles.length) { await themedAlert('Browse for files or a folder first.', { title: 'Nothing selected' }); return; }
  const playlist = await resolvePlaylistSelection($('playlist'));
  try {
    const out = await runMusicAddWithProgress($('add-btn'), pickedFiles, playlist);
    if (!out) return;
    log($('local-out'), out + '\nDone. Open Music on the phone — no reboot needed.');
    uploadedToast(out, playlist);
    await refreshPhone();
  } catch (error) {
    log($('local-out'), String(error), true);
    toast(`Could not add music: ${String(error)}`, 'err');
  } finally {
    endProgress();
  }
};

/* ---------- sync ---------- */

function parseSyncEntry(line) {
  const value = line.trim();
  const match = value.match(/^(.*?)\s+—\s+(.*?)\s+\[(.*)\](?:\s+\((.*)\))?$/);
  if (!match) return { artist: '', title: value, album: '', file: '' };
  return { artist: match[1], title: match[2], album: match[3], file: match[4] || '' };
}

function parseSyncPlan(output) {
  const plan = {
    toPhone: [], toComputer: [], artwork: 0,
    toPhoneCount: 0, toComputerCount: 0,
  };
  let section = null;
  for (const raw of stdoutOnly(output).split(/\r?\n/)) {
    const line = raw.trimEnd();
    let match = line.match(/^to phone \((\d+)\):$/);
    if (match) { section = 'toPhone'; plan.toPhoneCount = Number(match[1]); continue; }
    match = line.match(/^to computer \((\d+)\):$/);
    if (match) { section = 'toComputer'; plan.toComputerCount = Number(match[1]); continue; }
    match = line.match(/^artwork to repair \((\d+)\):$/);
    if (match) { section = 'artwork'; plan.artwork = Number(match[1]); continue; }
    if (!raw.startsWith('  ')) { section = null; continue; }
    if (section === 'toPhone') plan.toPhone.push(parseSyncEntry(line));
    if (section === 'toComputer') plan.toComputer.push(parseSyncEntry(line));
  }
  return plan;
}

function renderSyncRows(id, tracks, columns) {
  const body = $(id);
  body.textContent = '';
  if (!tracks.length) {
    const row = document.createElement('tr');
    const cell = el('td', 'sync-empty', columns === 5 ? 'Nothing needs to move to the iPhone.' : 'Nothing needs to move to the computer.');
    cell.colSpan = columns;
    row.append(cell);
    body.append(row);
    return;
  }
  tracks.forEach((track, index) => {
    const row = document.createElement('tr');
    const number = el('td', 'c-num', String(index + 1));
    const title = el('td', null, track.title || 'Untitled');
    const artist = el('td', null, track.artist || 'Unknown artist');
    const album = el('td', 'c-alb', track.album || '—');
    [title, artist, album].forEach((cell) => { cell.title = cell.textContent; });
    row.append(number, title, artist, album);
    if (columns === 5) {
      const file = el('td', 'c-file', track.file || '—');
      file.title = file.textContent;
      row.append(file);
    }
    body.append(row);
  });
}

function renderSyncPlan(output) {
  const plan = parseSyncPlan(output);
  renderSyncRows('sync-to-phone-rows', plan.toPhone, 5);
  renderSyncRows('sync-to-computer-rows', plan.toComputer, 4);
  $('sync-to-phone-count').textContent = `${plan.toPhoneCount} track${plan.toPhoneCount === 1 ? '' : 's'}`;
  $('sync-to-computer-count').textContent = `${plan.toComputerCount} track${plan.toComputerCount === 1 ? '' : 's'}`;
  $('sync-summary-phone').textContent = plan.toPhoneCount;
  $('sync-summary-computer').textContent = plan.toComputerCount;
  $('sync-summary-artwork').textContent = plan.artwork;
  $('sync-summary').hidden = false;
}

$('sync-check').onclick = () => busy($('sync-check'), async () => {
  if (!musicFolder) { await themedAlert('Set your music folder in Settings first.', { title: 'Music folder required' }); return; }
  const out = await core.invoke('sync_preview', { dir: musicFolder });
  log($('sync-out'), out);
  renderSyncPlan(out);
  toast('Sync preview ready — see the output for what would copy.');
});

$('sync-run').onclick = () => busy($('sync-run'), async () => {
  if (!musicFolder) { await themedAlert('Set your music folder in Settings first.', { title: 'Music folder required' }); return; }
  if (!await themedConfirm('Sync the phone and the music folder both ways? Nothing will be deleted.', {
    title: 'Sync music both ways', confirmLabel: 'Start sync',
  })) return;
  const out = await core.invoke('sync_now', { dir: musicFolder });
  log($('sync-out'), out);
  renderSyncPlan(out);
  toast('Sync finished — nothing is ever deleted; see the output for details.');
  await refreshLocal();
});
