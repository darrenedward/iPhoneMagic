/* Drag-and-drop from the phone track table onto a playlist row in the sidebar.
   Shares globals (el, $, log, toast, core, phoneSel, phoneView, refreshPhone,
   askPlaylistName) with app.js/music.js, which load before this file. A dragged
   row carries its own pid, or the whole ticked selection when its checkbox is
   on. Dropping on the dashed zone at the bottom creates a new playlist. */

const plNav = $('plist-nav');
let dragBadge = null;

function clearDragState() {
  if (dragBadge) { dragBadge.remove(); dragBadge = null; }
  plNav.classList.remove('dragging');
  document.querySelectorAll('.drag-on').forEach((n) => n.classList.remove('drag-on'));
}

$('phone-rows').addEventListener('dragstart', (e) => {
  const tr = e.target.closest('tr[data-pid]');
  if (!tr) return;
  const pids = phoneSel.has(tr.dataset.pid) ? [...phoneSel] : [tr.dataset.pid];
  e.dataTransfer.setData('text/plain', pids.join(','));
  e.dataTransfer.effectAllowed = 'copy';
  plNav.classList.add('dragging');
  if (pids.length > 1) {
    dragBadge = el('div', 'drag-badge', `${pids.length} songs`);
    dragBadge.style.left = e.clientX + 'px';
    dragBadge.style.top = e.clientY + 'px';
    document.body.append(dragBadge);
    e.dataTransfer.setDragImage(dragBadge, 18, 18);
  }
});

$('phone-rows').addEventListener('dragend', clearDragState);

plNav.addEventListener('dragover', (e) => {
  const row = e.target.closest('[data-pl], [data-pl-new]');
  if (!row) return;
  e.preventDefault();
  e.dataTransfer.dropEffect = 'copy';
  row.classList.add('drag-on');
});

plNav.addEventListener('dragleave', (e) => {
  const row = e.target.closest('[data-pl], [data-pl-new]');
  if (row) row.classList.remove('drag-on');
});

plNav.addEventListener('drop', async (e) => {
  const row = e.target.closest('[data-pl], [data-pl-new]');
  if (!row) return;
  e.preventDefault();
  row.classList.remove('drag-on');
  const pids = e.dataTransfer.getData('text/plain').split(',').filter(Boolean);
  if (!pids.length) return;
  try {
    let name = row.dataset.pl;
    if (row.hasAttribute('data-pl-new')) {
      name = await askPlaylistName();
      if (!name) return;
      await core.invoke('playlist_create', { name });
      phoneView = name;
    }
    const out = await core.invoke('playlist_pids', { name, pids });
    log($('mu-out'), out + `\nAdded to "${name}" by dragging — open Music on the phone (no reboot needed).`);
    toast(`Added ${pids.length} song(s) to "${name}".`);
    await refreshPhone();
  } catch (err) {
    await themedAlert(String(err), { title: 'Could not update playlist', kind: 'error' });
  }
});
