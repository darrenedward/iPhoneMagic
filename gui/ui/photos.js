/* Photos page: phone library, local folder, thumbnails, and two-way sync. */

let photoFolder = null;
let phonePhotos = [];
let phoneAlbums = [];
let phoneAlbumFilter = null;
let phoneAlbumSearch = '';
let localPhotos = [];
let phonePhotoSelection = new Set();
let localPhotoSelection = new Set();
const PHOTO_VIEW_SIZES = ['small', 'medium', 'large', 'extra-large'];
const PHOTO_VIEW_LABELS = ['Small', 'Medium', 'Large', 'Extra large'];
const photoViews = {
  phone: loadPhotoView('phone'),
  local: loadPhotoView('local'),
};
let phonePhotoCacheDir = null;
const phonePhotoCachedPaths = new Set();
let phoneThumbnailObserver = null;
let pendingPhoneThumbnails = new Map();
let phoneThumbnailBatchTimer = null;
let photoSyncMode = 'phone-to-local';
let photoSyncProgressPlan = null;
let photoSyncIsRunning = false;
const localPhotoSources = new Map();

const PHOTO_IMAGE_EXTENSIONS = new Set(['jpg', 'jpeg', 'png', 'heic', 'heif', 'webp', 'gif']);

function loadPhotoView(kind) {
  const fallback = { mode: 'details', size: 'medium' };
  try {
    const saved = JSON.parse(localStorage.getItem(`iphonemagic-photo-view-${kind}`) || 'null');
    return {
      mode: saved?.mode === 'icons' ? 'icons' : fallback.mode,
      size: PHOTO_VIEW_SIZES.includes(saved?.size) ? saved.size : fallback.size,
    };
  } catch {
    return fallback;
  }
}

function savePhotoView(kind) {
  try { localStorage.setItem(`iphonemagic-photo-view-${kind}`, JSON.stringify(photoViews[kind])); } catch { /* optional preference */ }
}

function photoViewSizeIndex(kind) {
  return PHOTO_VIEW_SIZES.indexOf(photoViews[kind].size);
}

function updatePhotoViewControls(kind) {
  const view = photoViews[kind];
  const prefix = kind === 'phone' ? 'photo-phone' : 'photo-local';
  const details = $(`${prefix}-details`);
  const icons = $(`${prefix}-icons`);
  const slider = $(`${prefix}-size`);
  const label = $(`${prefix}-size-label`);
  details.classList.toggle('active', view.mode === 'details');
  icons.classList.toggle('active', view.mode === 'icons');
  details.setAttribute('aria-pressed', String(view.mode === 'details'));
  icons.setAttribute('aria-pressed', String(view.mode === 'icons'));
  slider.value = String(photoViewSizeIndex(kind));
  slider.disabled = view.mode !== 'icons';
  label.textContent = PHOTO_VIEW_LABELS[photoViewSizeIndex(kind)];
}

function setPhotoView(kind, changes) {
  Object.assign(photoViews[kind], changes);
  savePhotoView(kind);
  updatePhotoViewControls(kind);
  if (kind === 'phone') renderPhonePhotos();
  else renderLocalPhotos();
}

function photoExtension(photo) {
  return String(photo.name || '').split('.').pop().toLowerCase();
}

function isPhotoImage(photo) {
  return PHOTO_IMAGE_EXTENSIONS.has(photoExtension(photo));
}

function formatPhotoSize(bytes) {
  const value = Number(bytes) || 0;
  if (value < 1024) return `${value} B`;
  if (value < 1024 * 1024) return `${(value / 1024).toFixed(0)} KiB`;
  if (value < 1024 * 1024 * 1024) return `${(value / 1048576).toFixed(1)} MiB`;
  return `${(value / 1073741824).toFixed(1)} GiB`;
}

function photoEmptyRow(message, colspan = 6) {
  const tr = el('tr');
  const td = el('td', 'hint', message);
  td.colSpan = colspan;
  tr.append(td);
  return tr;
}

function visiblePhonePhotos() {
  if (phoneAlbumFilter === null) return phonePhotos;
  const album = phoneAlbums.find((item) => item.id === phoneAlbumFilter);
  if (!album) return phonePhotos;
  const members = new Set(album.photo_ids || []);
  return phonePhotos.filter((photo) => members.has(photo.id));
}

function currentPhoneAlbum() {
  return phoneAlbums.find((item) => item.id === phoneAlbumFilter) || null;
}

function renderPhoneAlbums() {
  const nav = $('photo-album-nav');
  nav.textContent = '';
  const all = el('button', 'photo-album-item');
  all.type = 'button';
  all.classList.toggle('active', phoneAlbumFilter === null);
  all.append(el('span', 'album-icon', '▦'), el('span', 'album-label', 'All photos'));
  all.append(el('span', 'album-count', String(phonePhotos.length)));
  all.onclick = () => {
    phoneAlbumFilter = null;
    phonePhotoSelection.clear();
    renderPhoneAlbums();
    renderPhonePhotos();
  };
  nav.append(all);
  const query = phoneAlbumSearch.trim().toLocaleLowerCase();
  const albums = phoneAlbums.filter((album) => !query || album.title.toLocaleLowerCase().includes(query));
  if (!albums.length && phoneAlbums.length) nav.append(el('span', 'hint', 'No albums match that search.'));
  albums.forEach((album) => {
    const row = el('div', `photo-album-row${phoneAlbumFilter === album.id ? ' active' : ''}`);
    const item = el('button', 'photo-album-item');
    item.type = 'button';
    item.classList.toggle('active', phoneAlbumFilter === album.id);
    item.append(el('span', 'album-icon', '▧'), el('span', 'album-label', album.title));
    item.append(el('span', 'album-count', String(album.count)));
    item.title = `${album.count} photo${album.count === 1 ? '' : 's'}`;
    item.onclick = () => {
      phoneAlbumFilter = album.id;
      phonePhotoSelection.clear();
      renderPhoneAlbums();
      renderPhonePhotos();
    };
    const remove = el('button', 'photo-album-delete', '×');
    remove.type = 'button';
    remove.title = `Delete album “${album.title}”`;
    remove.onclick = async (event) => {
      event.stopPropagation();
      if (!await themedConfirm(`Delete “${album.title}”? The photos stay in the Library and in other albums.`, {
        title: 'Delete album', confirmLabel: 'Delete', kind: 'error',
      })) return;
      await busy(remove, async () => {
        await core.invoke('photos_album_delete', { id: album.id });
        if (phoneAlbumFilter === album.id) phoneAlbumFilter = null;
        phoneAlbums = await loadPhotoAlbums();
        renderPhonePhotos();
        toast(`Album “${album.title}” deleted.`);
      });
    };
    row.append(item, remove);
    nav.append(row);
  });
  renderPhotoAlbumTarget();
}

function renderPhotoAlbumTarget() {
  const select = $('photo-album-target');
  const previous = select.value;
  select.textContent = '';
  const first = document.createElement('option');
  first.value = '';
  first.textContent = phoneAlbums.length ? 'Add to album…' : 'Create an album first';
  select.append(first);
  phoneAlbums.forEach((album) => {
    const option = document.createElement('option');
    option.value = String(album.id);
    option.textContent = album.title;
    select.append(option);
  });
  if (phoneAlbums.some((album) => String(album.id) === previous)) select.value = previous;
  select.disabled = !phoneAlbums.length;
  const selected = phonePhotoSelection.size;
  $('photo-album-add').disabled = !selected || !select.value;
  const canRemove = phoneAlbumFilter !== null && selected;
  $('photo-album-remove').hidden = phoneAlbumFilter === null;
  $('photo-album-remove').disabled = !canRemove;
}

function showPhotoPreviewFailure(thumb, image) {
  thumb.classList.remove('loading');
  image?.remove();
  thumb.textContent = 'No preview';
}

function schedulePhoneThumbnailBatch() {
  if (phoneThumbnailBatchTimer) return;
  phoneThumbnailBatchTimer = setTimeout(() => {
    phoneThumbnailBatchTimer = null;
    void loadPhoneThumbnailBatch();
  }, 80);
}

async function loadPhoneThumbnailBatch() {
  const batch = [...pendingPhoneThumbnails.values()].slice(0, 20);
  batch.forEach((item) => pendingPhoneThumbnails.delete(item.photo.path));
  if (!batch.length) return;
  const missing = batch
    .map((item) => item.photo.path)
    .filter((path) => !phonePhotoCachedPaths.has(path));
  try {
    if (missing.length) {
      phonePhotoCacheDir = await core.invoke('photos_phone_cache', {
        paths: missing,
        reset: !phonePhotoCacheDir,
      });
      missing.forEach((path) => phonePhotoCachedPaths.add(path));
    }
    batch.forEach(({ photo, thumb, image }) => {
      void resolvePhotoSource(photo, 'phone').then((source) => {
        if (!source) throw new Error('phone thumbnail not cached');
        image.src = source;
        image.onload = () => thumb.classList.remove('loading');
      }).catch(() => showPhotoPreviewFailure(thumb, image));
    });
  } catch {
    batch.forEach(({ thumb, image }) => showPhotoPreviewFailure(thumb, image));
  }
  if (pendingPhoneThumbnails.size) schedulePhoneThumbnailBatch();
}

function resetPhoneThumbnailObserver() {
  phoneThumbnailObserver?.disconnect();
  phoneThumbnailObserver = null;
  pendingPhoneThumbnails.clear();
  if (phoneThumbnailBatchTimer) {
    clearTimeout(phoneThumbnailBatchTimer);
    phoneThumbnailBatchTimer = null;
  }
  if ('IntersectionObserver' in window) {
    phoneThumbnailObserver = new IntersectionObserver((entries) => {
      entries.filter((entry) => entry.isIntersecting).forEach((entry) => {
        const thumb = entry.target;
        const photo = phonePhotos.find((item) => item.id === thumb.dataset.phonePhotoId);
        const image = thumb.querySelector('img');
        if (photo && image && !phonePhotoCachedPaths.has(photo.path)) {
          pendingPhoneThumbnails.set(photo.path, { photo, thumb, image });
          schedulePhoneThumbnailBatch();
        }
        phoneThumbnailObserver?.unobserve(thumb);
      });
    }, { rootMargin: '160px' });
  }
}

function bindPhoneThumbnailCells() {
  const cells = document.querySelectorAll('#photo-phone-rows .photo-thumb[data-phone-photo-id], #photo-phone-grid .photo-thumb[data-phone-photo-id]');
  cells.forEach((thumb) => {
    const photo = phonePhotos.find((item) => item.id === thumb.dataset.phonePhotoId);
    const image = thumb.querySelector('img');
    if (!photo || !image) return;
    if (phonePhotoCachedPaths.has(photo.path)) {
      void resolvePhotoSource(photo, 'phone').then((source) => {
        image.src = source;
        image.onload = () => thumb.classList.remove('loading');
      }).catch(() => showPhotoPreviewFailure(thumb, image));
    } else if (phoneThumbnailObserver) {
      phoneThumbnailObserver.observe(thumb);
    } else {
      pendingPhoneThumbnails.set(photo.path, { photo, thumb, image });
    }
  });
  if (!phoneThumbnailObserver) schedulePhoneThumbnailBatch();
}

function photoThumbElement(photo, sourceKind, showThumbnail = true, lazyPhone = false) {
  const thumb = el('div', 'photo-thumb');
  if (!showThumbnail) {
    thumb.textContent = '—';
    return thumb;
  }
  if (sourceKind === 'phone' && lazyPhone) thumb.dataset.phonePhotoId = photo.id;
  if (!isPhotoImage(photo)) {
    thumb.textContent = 'Video';
    return thumb;
  }
  thumb.classList.add('loading');
  const image = document.createElement('img');
  image.alt = photo.name || 'Photo';
  image.loading = 'lazy';
  image.onerror = () => {
    thumb.classList.remove('loading');
    image.remove();
    thumb.textContent = 'No preview';
  };
  thumb.append(image);
  if (sourceKind === 'phone') {
    if (phonePhotoCachedPaths.has(photo.path)) {
      void resolvePhotoSource(photo, 'phone').then((source) => {
        image.src = source;
        image.onload = () => thumb.classList.remove('loading');
      }).catch(() => showPhotoPreviewFailure(thumb, image));
    } else if (!lazyPhone) {
      thumb.classList.remove('loading');
      image.remove();
      thumb.textContent = '—';
    }
    return thumb;
  }
  void resolvePhotoSource(photo, sourceKind).then((source) => {
    if (!source) throw new Error('no photo source');
    image.src = source;
    image.onload = () => thumb.classList.remove('loading');
  }).catch(() => {
    thumb.classList.remove('loading');
    image.remove();
    thumb.textContent = 'No preview';
  });
  return thumb;
}

function photoThumbCell(photo, sourceKind, showThumbnail = true, lazyPhone = false) {
  const td = el('td', 'c-photo-preview');
  td.append(photoThumbElement(photo, sourceKind, showThumbnail, lazyPhone));
  return td;
}

async function resolvePhotoSource(photo, sourceKind) {
  if (sourceKind === 'phone') {
    if (!phonePhotoCacheDir || !phonePhotoCachedPaths.has(photo.path)) return null;
    const relative = String(photo.relative || '').replace(/^\/+/, '');
    return core.convertFileSrc(`${phonePhotoCacheDir}/${relative}`);
  }
  if (!photoFolder) return null;
  if (!localPhotoSources.has(photo.path)) {
    const path = await core.invoke('photos_local_source', { path: photo.path, dir: photoFolder });
    localPhotoSources.set(photo.path, core.convertFileSrc(path));
  }
  return localPhotoSources.get(photo.path);
}

function photoNameCell(photo) {
  const td = el('td');
  const name = el('div', 'photo-name', photo.name || 'Unnamed photo');
  name.title = photo.name || '';
  td.append(name);
  return td;
}

function photoPathCell(value) {
  const td = el('td');
  const path = el('div', 'photo-path', value || '—');
  path.title = value || '';
  td.append(path);
  return td;
}

function renderPhotoGrid(gridId, photos, sourceKind, selection) {
  const grid = $(gridId);
  grid.textContent = '';
  grid.dataset.size = photoViews[sourceKind].size;
  if (!photos.length) {
    grid.append(el('div', 'photo-grid-empty', 'No photos to display.'));
    return;
  }
  photos.forEach((photo) => {
    const tile = el('article', 'photo-tile');
    tile.dataset.photoId = photo.id;
    const checkLabel = el('label', 'photo-tile-check');
    const check = document.createElement('input');
    check.type = 'checkbox';
    check.checked = selection.has(photo.id);
    check.setAttribute('aria-label', `Select ${photo.name || 'photo'}`);
    checkLabel.append(check);
    const preview = photoThumbElement(photo, sourceKind, true, sourceKind === 'phone');
    preview.classList.add('photo-tile-preview');
    const name = el('div', 'photo-tile-name', photo.name || 'Unnamed photo');
    name.title = photo.name || '';
    const meta = el('div', 'photo-tile-meta', formatPhotoSize(photo.size));
    tile.append(checkLabel, preview, name, meta);
    grid.append(tile);
  });
}

function updatePhotoPane(kind) {
  const prefix = kind === 'phone' ? 'photo-phone' : 'photo-local';
  const view = photoViews[kind];
  $(`${prefix}-table`).hidden = view.mode === 'icons';
  $(`${prefix}-grid`).hidden = view.mode !== 'icons';
  $(`${prefix}-grid`).dataset.size = view.size;
  updatePhotoViewControls(kind);
}

function renderPhonePhotos() {
  resetPhoneThumbnailObserver();
  const photos = visiblePhonePhotos();
  const album = currentPhoneAlbum();
  const body = $('photo-phone-rows');
  const grid = $('photo-phone-grid');
  body.textContent = '';
  grid.textContent = '';
  if (photoViews.phone.mode === 'icons') {
    renderPhotoGrid('photo-phone-grid', photos, 'phone', phonePhotoSelection);
  } else if (!photos.length) {
    body.append(photoEmptyRow(album ? `No Library photos are currently linked to “${album.title}”.` : 'No photos found on the phone.'));
  } else {
    photos.forEach((photo, index) => {
      const tr = el('tr');
      tr.dataset.photoId = photo.id;
      const check = document.createElement('input');
      check.type = 'checkbox';
      check.checked = phonePhotoSelection.has(photo.id);
      check.setAttribute('aria-label', `Select ${photo.name}`);
      const checkTd = el('td', 'c-check');
      checkTd.append(check);
      tr.append(
        checkTd,
        el('td', 'c-num', String(index + 1)),
        photoThumbCell(photo, 'phone', true, true),
        photoNameCell(photo),
        el('td', 'photo-size', formatPhotoSize(photo.size)),
        photoPathCell(photo.path)
      );
      body.append(tr);
    });
  }
  bindPhoneThumbnailCells();
  $('photo-phone-count').textContent = `${photos.length} photo${photos.length === 1 ? '' : 's'}`;
  const selected = photos.filter((photo) => phonePhotoSelection.has(photo.id)).length;
  $('photo-phone-selected').textContent = selected ? `${selected} selected` : 'no selection';
  $('photo-phone-title').textContent = album ? album.title : 'All photos';
  $('photo-phone-subtitle').textContent = album
    ? 'Album membership is independent of the Library; removing a photo here will not delete it.'
    : photoViews.phone.mode === 'icons'
      ? 'Browse the phone Library visually; select photos before adding them to an album.'
      : 'Browse the phone Library in Details view, with previews and file information.';
  $('photo-phone-hint').textContent = photos.length
    ? 'Thumbnails are loaded from a temporary local cache; the phone originals are unchanged.'
    : (album ? 'Select All photos, then tick photos to add them to an album.' : 'Refresh to load the phone Library.');
  setCheckStates(photos.length, selected, $('photo-phone-all'));
  renderPhotoAlbumTarget();
  updatePhotoPane('phone');
}

function renderLocalPhotos() {
  const body = $('photo-local-rows');
  const grid = $('photo-local-grid');
  body.textContent = '';
  grid.textContent = '';
  if (photoViews.local.mode === 'icons') {
    if (!photoFolder) grid.append(el('div', 'photo-grid-empty', 'Choose a local photos folder in Settings.'));
    else if (!localPhotos.length) grid.append(el('div', 'photo-grid-empty', 'No supported photos found in the selected folder.'));
    else renderPhotoGrid('photo-local-grid', localPhotos, 'local', localPhotoSelection);
  } else if (!photoFolder) {
    body.append(photoEmptyRow('Choose a local photos folder in Settings.'));
  } else if (!localPhotos.length) {
    body.append(photoEmptyRow('No supported photos found in the selected folder.'));
  } else {
    localPhotos.forEach((photo, index) => {
      const tr = el('tr');
      tr.dataset.photoId = photo.id;
      const check = document.createElement('input');
      check.type = 'checkbox';
      check.checked = localPhotoSelection.has(photo.id);
      check.setAttribute('aria-label', `Select ${photo.name}`);
      const checkTd = el('td', 'c-check');
      checkTd.append(check);
      tr.append(
        checkTd,
        el('td', 'c-num', String(index + 1)),
        photoThumbCell(photo, 'local'),
        photoNameCell(photo),
        el('td', 'photo-size', formatPhotoSize(photo.size)),
        photoPathCell(photo.relative)
      );
      body.append(tr);
    });
  }
  $('photo-local-count').textContent = `${localPhotos.length} photo${localPhotos.length === 1 ? '' : 's'}`;
  const selected = localPhotoSelection.size;
  $('photo-local-selected').textContent = selected ? `${selected} selected` : 'no selection';
  const trash = $('photo-local-trash');
  trash.disabled = !selected;
  trash.textContent = selected ? `Move ${selected} to Trash` : 'Move selected to Trash';
  trash.title = selected
    ? `Move ${selected} selected local photo${selected === 1 ? '' : 's'} to the system Trash`
    : 'Select one or more local photos first.';
  $('photo-local-folder').textContent = photoFolder || 'not set — choose a folder in Settings';
  $('photo-local-hint').textContent = photoFolder
    ? photoViews.local.mode === 'icons'
      ? 'Select photos visually, then use the phone or sync actions when you are ready.'
      : 'Local photos are read recursively from the folder configured in Settings.'
    : 'Choose a local photos folder in Settings to begin.';
  setCheckStates(localPhotos.length, selected, $('photo-local-all'));
  updatePhotoPane('local');
}

async function refreshPhonePhotos({ loadThumbnails = true } = {}) {
  [phonePhotos, phoneAlbums] = await Promise.all([
    core.invoke('photos_phone_list'),
    loadPhotoAlbums(),
  ]);
  phonePhotoSelection.clear();
  phonePhotoCacheDir = null;
  phonePhotoCachedPaths.clear();
  void loadThumbnails;
  if (phoneAlbumFilter !== null && !phoneAlbums.some((album) => album.id === phoneAlbumFilter)) phoneAlbumFilter = null;
  renderPhoneAlbums();
  renderPhonePhotos();
}

async function loadPhotoAlbums() {
  const albums = await core.invoke('photos_albums');
  return Array.isArray(albums) ? albums : [];
}

async function refreshLocalPhotos() {
  localPhotoSelection.clear();
  localPhotoSources.clear();
  if (!photoFolder) {
    localPhotos = [];
    renderLocalPhotos();
    return;
  }
  localPhotos = await core.invoke('photos_local_list', { dir: photoFolder });
  renderLocalPhotos();
}

function photoKey(photo) {
  return String(photo.name || '').toLocaleLowerCase();
}

function isPushablePhoto(photo) {
  return new Set(['jpg', 'jpeg', 'png']).has(photoExtension(photo));
}

function buildPhotoSyncPlan() {
  const phoneNames = new Set(phonePhotos.map(photoKey));
  const localNames = new Set(localPhotos.map(photoKey));
  const missingOnPhone = localPhotos.filter((photo) => !phoneNames.has(photoKey(photo)));
  const missingLocally = phonePhotos.filter((photo) => !localNames.has(photoKey(photo)));
  return {
    toPhone: missingOnPhone,
    toComputer: missingLocally,
    pullFiles: missingLocally.map((photo) => photo.path),
    pushFiles: photoSyncMode === 'two-way'
      ? missingOnPhone.filter(isPushablePhoto).map((photo) => photo.path)
      : [],
  };
}

function photoSyncFileName(path) {
  return String(path || '').split(/[\\/]/).pop() || path || 'photo';
}

function setPhotoSyncProgress(title, current, done, total) {
  $('photo-sync-progress').hidden = false;
  $('photo-sync-progress-title').textContent = title;
  $('photo-sync-progress-current').textContent = current;
  $('photo-sync-progress-count').textContent = `${done} of ${total}`;
  $('photo-sync-progress-fill').style.width = `${total ? Math.round((done / total) * 100) : 100}%`;
}

function resetPhotoSyncProgress() {
  if (photoSyncIsRunning) return false;
  photoSyncProgressPlan = null;
  $('photo-sync-progress').hidden = true;
  $('photo-sync-progress-title').textContent = 'Preparing photo sync…';
  $('photo-sync-progress-current').textContent = 'Waiting to start.';
  $('photo-sync-progress-count').textContent = '0 of 0';
  $('photo-sync-progress-fill').style.width = '0%';
  return true;
}

function startPhotoSyncProgress(plan) {
  photoSyncIsRunning = true;
  $('photo-sync-check').disabled = true;
  photoSyncProgressPlan = {
    pullTotal: plan.pullFiles.length,
    pushTotal: plan.pushFiles.length,
    pullDone: 0,
    pushDone: 0,
  };
  setPhotoSyncProgress(
    'Preparing photo sync…',
    `Found ${plan.pullFiles.length + plan.pushFiles.length} photo(s) to copy.`,
    0,
    plan.pullFiles.length + plan.pushFiles.length,
  );
}

function applyPhotoSyncProgress(payload) {
  if (!photoSyncProgressPlan) return;
  const isPull = payload.direction === 'to-computer';
  if (isPull) photoSyncProgressPlan.pullDone = payload.done;
  else photoSyncProgressPlan.pushDone = payload.done;
  const done = photoSyncProgressPlan.pullDone + photoSyncProgressPlan.pushDone;
  const total = photoSyncProgressPlan.pullTotal + photoSyncProgressPlan.pushTotal;
  const direction = isPull ? 'to computer' : 'to iPhone';
  const state = payload.state === 'skipped' ? 'Skipped' : 'Copied';
  setPhotoSyncProgress(
    `Syncing ${direction}…`,
    `${state} ${photoSyncFileName(payload.file)}`,
    done,
    total,
  );
}

function finishPhotoSyncProgress(message, success = true) {
  if (!photoSyncProgressPlan) return;
  photoSyncIsRunning = false;
  $('photo-sync-check').disabled = false;
  const total = photoSyncProgressPlan.pullTotal + photoSyncProgressPlan.pushTotal;
  const done = success ? total : photoSyncProgressPlan.pullDone + photoSyncProgressPlan.pushDone;
  setPhotoSyncProgress(success ? 'Photo sync complete' : 'Photo sync stopped', message, done, total);
}

function renderPhotoSyncRows(id, photos, sourceKind) {
  const body = $(id);
  body.textContent = '';
  if (!photos.length) {
    body.append(photoEmptyRow('Nothing to copy.', 4));
    return;
  }
  photos.forEach((photo, index) => {
    const tr = el('tr');
    tr.append(
      el('td', 'c-num', String(index + 1)),
      photoThumbCell(photo, sourceKind, sourceKind !== 'phone' || !!phonePhotoCacheDir),
      photoNameCell(photo),
      el('td', 'photo-size', formatPhotoSize(photo.size))
    );
    body.append(tr);
  });
}

function renderPhotoSync() {
  const plan = buildPhotoSyncPlan();
  const toPhone = photoSyncMode === 'two-way' ? plan.toPhone : [];
  const toComputer = plan.toComputer;
  $('photo-sync-summary').hidden = false;
  $('photo-sync-summary-phone').textContent = String(toPhone.length);
  $('photo-sync-summary-computer').textContent = String(toComputer.length);
  $('photo-sync-summary-total').textContent = String(phonePhotos.length);
  $('photo-sync-to-phone-count').textContent = photoSyncMode !== 'two-way'
    ? 'not selected'
    : `${toPhone.length} photo${toPhone.length === 1 ? '' : 's'}`;
  $('photo-sync-to-computer-count').textContent = `${toComputer.length} photo${toComputer.length === 1 ? '' : 's'}`;
  renderPhotoSyncRows('photo-sync-to-phone-rows', toPhone, 'local');
  renderPhotoSyncRows('photo-sync-to-computer-rows', toComputer, 'phone');
  $('photo-sync-out').textContent = `Preview found ${toPhone.length} photo(s) to copy to the iPhone and ${toComputer.length} photo(s) to copy to the computer. Matching uses the filename; nothing is deleted.`;
}

function updatePhotoSyncMode() {
  const descriptions = {
    'phone-to-local': 'Phone → computer is the safe default: existing filenames are skipped.',
    'two-way': 'Missing photos are copied in both directions; nothing is deleted.',
  };
  $('photo-sync-description').textContent = descriptions[photoSyncMode];
  $('photo-sync-mode-label').textContent = photoSyncMode === 'two-way'
    ? 'Two-way · copy missing both ways'
    : 'Phone → computer · skip existing';
  if (phonePhotos.length || localPhotos.length) renderPhotoSync();
}

async function loadPhotoSettings() {
  try {
    const [folder, mode] = await Promise.all([
      core.invoke('get_photos_folder'),
      core.invoke('get_photos_sync_mode'),
    ]);
    photoFolder = folder;
    photoSyncMode = mode === 'two-way' ? 'two-way' : 'phone-to-local';
  } catch {
    photoFolder = null;
    photoSyncMode = 'phone-to-local';
  }
  $('st-photo-sync-mode').value = photoSyncMode;
  updatePhotoSyncMode();
  $('st-photos-folder').textContent = photoFolder || 'not set';
  $('photo-folder-hint').textContent = photoFolder ? `· ${photoFolder}` : '· choose a local photos folder in Settings';
  $('photo-sync-folder').textContent = `folder: ${photoFolder || 'not set'}`;
  renderLocalPhotos();
  if (photoFolder) await refreshLocalPhotos();
}

$('st-photos-pick').onclick = () => busy($('st-photos-pick'), async () => {
  const dir = await pickFolder('Choose your iPhoneMagic photos folder');
  if (!dir) return;
  await core.invoke('set_photos_folder', { path: dir });
  photoFolder = dir;
  $('st-photos-folder').textContent = dir;
  $('photo-folder-hint').textContent = `· ${dir}`;
  $('photo-sync-folder').textContent = `folder: ${dir}`;
  await refreshLocalPhotos();
  window.dispatchEvent(new Event('photos-folder-changed'));
  toast('Photos folder saved.');
});

$('st-photo-sync-mode').onchange = async (event) => {
  const select = event.currentTarget;
  const mode = select.value === 'two-way' ? 'two-way' : 'phone-to-local';
  select.disabled = true;
  try {
    await core.invoke('set_photos_sync_mode', { mode });
    photoSyncMode = mode;
    updatePhotoSyncMode();
    toast(`Photo sync mode set to ${mode === 'two-way' ? 'two-way' : 'phone to computer'}.`);
  } catch (error) {
    select.value = photoSyncMode;
    toast(`Could not save photo sync mode: ${String(error)}`, 'err');
  } finally {
    select.disabled = false;
  }
};

$('photo-phone-refresh').onclick = () => busy($('photo-phone-refresh'), async () => {
  await refreshPhonePhotos();
  log($('photo-phone-out'), `Loaded ${phonePhotos.length} phone photo(s).`);
});

function bindPhotoViewControls(kind) {
  const prefix = kind === 'phone' ? 'photo-phone' : 'photo-local';
  $(`${prefix}-details`).onclick = () => setPhotoView(kind, { mode: 'details' });
  $(`${prefix}-icons`).onclick = () => setPhotoView(kind, { mode: 'icons' });
  $(`${prefix}-size`).oninput = (event) => {
    const index = Math.max(0, Math.min(PHOTO_VIEW_SIZES.length - 1, Number(event.currentTarget.value)));
    setPhotoView(kind, { size: PHOTO_VIEW_SIZES[index] });
  };
  updatePhotoViewControls(kind);
}

bindPhotoViewControls('phone');
bindPhotoViewControls('local');

function askPhotoAlbumName() {
  return new Promise((resolve) => {
    const back = el('div', 'dlg-back');
    const card = el('div', 'dlg');
    const input = document.createElement('input');
    input.type = 'text';
    input.placeholder = 'Album name';
    input.maxLength = 80;
    const cancel = el('button', 'ghost', 'Cancel');
    const create = el('button', 'act', 'Create');
    cancel.type = 'button';
    create.type = 'button';
    const row = el('div', 'row dlg-row');
    row.append(cancel, create);
    card.append(el('h2', null, 'New photo album'), input, row);
    back.append(card);
    const done = (value) => {
      back.remove();
      document.removeEventListener('keydown', onKey);
      resolve(value);
    };
    const onKey = (event) => {
      if (event.key === 'Escape') done(null);
      if (event.key === 'Enter') done(input.value.trim() || null);
    };
    cancel.onclick = () => done(null);
    create.onclick = () => done(input.value.trim() || null);
    back.onmousedown = (event) => { if (event.target === back) done(null); };
    document.addEventListener('keydown', onKey);
    document.body.append(back);
    input.focus();
  });
}

$('photo-album-new').onclick = async () => {
  const title = await askPhotoAlbumName();
  if (!title) return;
  await busy($('photo-album-new'), async () => {
    await core.invoke('photos_album_create', { title });
    phoneAlbums = await loadPhotoAlbums();
    const created = phoneAlbums.find((album) => album.title.toLocaleLowerCase() === title.toLocaleLowerCase());
    if (created) phoneAlbumFilter = created.id;
    renderPhoneAlbums();
    renderPhonePhotos();
    toast(`Album “${title}” created.`);
  });
};

$('photo-album-search').oninput = (event) => {
  phoneAlbumSearch = event.currentTarget.value;
  renderPhoneAlbums();
};

$('photo-album-target').onchange = () => renderPhotoAlbumTarget();

$('photo-album-add').onclick = () => busy($('photo-album-add'), async () => {
  const albumId = Number($('photo-album-target').value);
  const files = visiblePhonePhotos().filter((photo) => phonePhotoSelection.has(photo.id)).map((photo) => photo.path);
  if (!albumId || !files.length) return;
  const out = await core.invoke('photos_album_add', { id: albumId, files });
  log($('photo-phone-out'), out);
  phoneAlbums = await loadPhotoAlbums();
  phonePhotoSelection.clear();
  renderPhoneAlbums();
  renderPhonePhotos();
  toast('Photos added to the album.');
});

$('photo-album-remove').onclick = () => busy($('photo-album-remove'), async () => {
  if (phoneAlbumFilter === null) return;
  const files = visiblePhonePhotos().filter((photo) => phonePhotoSelection.has(photo.id)).map((photo) => photo.path);
  if (!files.length) return;
  const out = await core.invoke('photos_album_remove', { id: phoneAlbumFilter, files });
  log($('photo-phone-out'), out);
  phoneAlbums = await loadPhotoAlbums();
  phonePhotoSelection.clear();
  renderPhoneAlbums();
  renderPhonePhotos();
  toast('Photos removed from the album.');
});

$('photo-phone-pull').onclick = () => busy($('photo-phone-pull'), async () => {
  if (!photoFolder) { await themedAlert('Choose a local photos folder in Settings first.', { title: 'Photos folder required' }); return; }
  if (!await themedConfirm('Download the phone camera roll into the configured local folder? Existing files are skipped.', {
    title: 'Download phone photos', confirmLabel: 'Download',
  })) return;
  const out = await core.invoke('photos_pull_skip_existing', { dir: photoFolder });
  log($('photo-phone-out'), out);
  toast('Phone photos downloaded to the local folder.');
  await refreshLocalPhotos();
});

$('photo-local-refresh').onclick = () => busy($('photo-local-refresh'), refreshLocalPhotos);

$('photo-local-trash').onclick = async () => {
  if (!photoFolder || !localPhotoSelection.size) return;
  const selected = localPhotos.filter((photo) => localPhotoSelection.has(photo.id));
  if (!selected.length) return;
  if (!await themedConfirm(
    `Move ${selected.length} selected local photo${selected.length === 1 ? '' : 's'} to the system Trash? They will disappear from this local library, but will not be removed from the iPhone.`,
    { title: 'Move local photos to Trash', confirmLabel: 'Move to Trash', kind: 'error' },
  )) return;
  await busy($('photo-local-trash'), async () => {
    try {
      const out = await core.invoke('trash_local_photos', {
        paths: selected.map((photo) => photo.path),
        dir: photoFolder,
      });
      localPhotoSelection.clear();
      log($('photo-local-out'), out);
      toast(out);
      await refreshLocalPhotos();
    } catch (error) {
      log($('photo-local-out'), String(error), true);
      toast(`Could not move local photos to Trash: ${String(error)}`, 'err');
    }
  });
};

$('photo-local-push').onclick = () => busy($('photo-local-push'), async () => {
  if (!photoFolder) { await themedAlert('Choose a local photos folder in Settings first.', { title: 'Photos folder required' }); return; }
  if (!await themedConfirm('Send all photos in the configured local folder to the phone camera roll?', {
    title: 'Send photos to iPhone', confirmLabel: 'Send photos',
  })) return;
  const out = await core.invoke('photos_push', { dir: photoFolder });
  log($('photo-local-out'), out);
  toast('Local photos sent to the phone.');
  await refreshPhonePhotos({ loadThumbnails: false });
});

$('photo-phone-rows').addEventListener('change', (event) => {
  if (event.target.type !== 'checkbox') return;
  const id = event.target.closest('tr').dataset.photoId;
  if (event.target.checked) phonePhotoSelection.add(id); else phonePhotoSelection.delete(id);
  renderPhonePhotos();
});

$('photo-phone-grid').addEventListener('change', (event) => {
  if (event.target.type !== 'checkbox') return;
  const id = event.target.closest('.photo-tile').dataset.photoId;
  if (event.target.checked) phonePhotoSelection.add(id); else phonePhotoSelection.delete(id);
  renderPhonePhotos();
});

$('photo-phone-all').onchange = () => {
  phonePhotoSelection.clear();
  if ($('photo-phone-all').checked) visiblePhonePhotos().forEach((photo) => phonePhotoSelection.add(photo.id));
  renderPhonePhotos();
};

$('photo-local-rows').addEventListener('change', (event) => {
  if (event.target.type !== 'checkbox') return;
  const id = event.target.closest('tr').dataset.photoId;
  if (event.target.checked) localPhotoSelection.add(id); else localPhotoSelection.delete(id);
  renderLocalPhotos();
});

$('photo-local-grid').addEventListener('change', (event) => {
  if (event.target.type !== 'checkbox') return;
  const id = event.target.closest('.photo-tile').dataset.photoId;
  if (event.target.checked) localPhotoSelection.add(id); else localPhotoSelection.delete(id);
  renderLocalPhotos();
});

$('photo-local-all').onchange = () => {
  localPhotoSelection.clear();
  if ($('photo-local-all').checked) localPhotos.forEach((photo) => localPhotoSelection.add(photo.id));
  renderLocalPhotos();
};

$('photo-sync-check').onclick = () => busy($('photo-sync-check'), async () => {
  if (!resetPhotoSyncProgress()) return;
  await refreshLocalPhotos();
  await refreshPhonePhotos({ loadThumbnails: false });
  renderPhotoSync();
  log($('photo-sync-out'), 'Preview refreshed. Nothing has been copied.');
});

$('photo-sync-run').onclick = () => busy($('photo-sync-run'), async () => {
  if (!photoFolder) { await themedAlert('Choose a local photos folder in Settings first.', { title: 'Photos folder required' }); return; }
  await refreshLocalPhotos();
  if (devicePresent) await refreshPhonePhotos({ loadThumbnails: false });
  renderPhotoSync();
  const plan = buildPhotoSyncPlan();
  startPhotoSyncProgress(plan);
  const total = plan.pullFiles.length + plan.pushFiles.length;
  if (!total) {
    finishPhotoSyncProgress(`Everything is already synchronized with ${photoFolder}.`);
    log($('photo-sync-out'), `Nothing to copy. The phone and folder already match.`);
    toast('Photos are already synchronized.');
    return;
  }
  const output = [];
  try {
    if (plan.pullFiles.length) {
      output.push(await core.invoke('photos_pull_progress', {
        dir: photoFolder,
        files: plan.pullFiles,
      }));
    }
    if (plan.pushFiles.length) {
      output.push(await core.invoke('photos_push_progress', {
        dir: photoFolder,
        files: plan.pushFiles,
      }));
    }
    const summary = photoSyncMode === 'two-way'
      ? `Successfully synced ${total} photo(s): ${plan.pullFiles.length} to the computer and ${plan.pushFiles.length} to the iPhone.`
      : `Successfully synced ${plan.pullFiles.length} photo(s) to ${photoFolder}. Existing files were skipped.`;
    finishPhotoSyncProgress(summary);
    log($('photo-sync-out'), `${summary}\n\n${output.join('\n')}`);
    toast('Photo sync completed successfully.');
  } catch (error) {
    const message = String(error);
    finishPhotoSyncProgress(`Sync stopped: ${message}`, false);
    log($('photo-sync-out'), message, true);
    toast(`Photo sync failed: ${message}`, 'err');
  } finally {
    await refreshLocalPhotos();
    if (devicePresent) await refreshPhonePhotos({ loadThumbnails: false });
    renderPhotoSync();
  }
});

document.querySelector('#page-photos .subtab[data-tab="photos-phone"]').addEventListener('click', () => {
  if (!phonePhotos.length && devicePresent) void busy($('photo-phone-refresh'), refreshPhonePhotos);
});
document.querySelector('#page-photos .subtab[data-tab="photos-local"]').addEventListener('click', () => {
  if (photoFolder && !localPhotos.length) void busy($('photo-local-refresh'), refreshLocalPhotos);
});
document.querySelector('#page-photos .subtab[data-tab="photos-sync"]').addEventListener('click', () => {
  if (photoFolder && !localPhotos.length) void busy($('photo-sync-check'), async () => {
    await refreshLocalPhotos();
    if (devicePresent) await refreshPhonePhotos({ loadThumbnails: false });
    renderPhotoSync();
  });
});

document.querySelector('.nav-row[data-page="photos"]').addEventListener('click', () => {
  if (!phonePhotos.length && devicePresent) void busy($('photo-phone-refresh'), refreshPhonePhotos);
});

updatePhotoSyncMode();
void window.__TAURI__.event.listen('photo-sync-progress', (event) => {
  applyPhotoSyncProgress(event.payload);
});
void loadPhotoSettings();
