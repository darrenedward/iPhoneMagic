/* Contacts manager: live phone sync -> editable local workspace -> import/export. */

let contactRecords = [];
let phoneContactRecords = [];
let phoneContactsLoaded = false;
let phoneContactSource = null;
let selectedContactId = null;
let contactSearch = '';
let contactsDirty = false;
let dirtyContactIds = new Set();
let contactsLoaded = false;
let activeContactView = 'local';
let contactSources = [];
let selectedContactSource = null;
let contactSourcesLoaded = false;
let localSourceAutoImportAttempted = false;
let contactSyncMode = 'two-way';
let contactSyncModeLoaded = false;
let contactsAutoRefreshInFlight = false;

function blankContact() {
  return {
    id: 0,
    first: '',
    last: '',
    middle: '',
    prefix: '',
    suffix: '',
    nickname: '',
    organization: '',
    department: '',
    job_title: '',
    birthday: '',
    phonetic_first: '',
    phonetic_middle: '',
    phonetic_last: '',
    note: '',
    extra_fields: [],
    entries: [],
  };
}

function contactName(contact) {
  const name = [contact.prefix, contact.first, contact.middle, contact.last, contact.suffix]
    .filter(Boolean).join(' ').trim();
  const formattedName = contact.extra_fields?.find((field) => field.name?.toLocaleLowerCase() === 'fn')?.value?.trim();
  return name || formattedName || contact.organization || contact.nickname || 'Unnamed contact';
}

function contactDetail(contact) {
  const email = contact.email_summary || contact.entries?.find((entry) => entry.kind === 'email')?.value || '';
  const phone = contact.phone_summary || contact.entries?.find((entry) => entry.kind === 'phone')?.value || '';
  return [email, phone, contact.organization].filter(Boolean).join(' · ')
    || 'No email, phone, or organization';
}

function compareContacts(left, right) {
  return contactName(left).localeCompare(contactName(right), undefined, { sensitivity: 'base' })
    || contactDetail(left).localeCompare(contactDetail(right), undefined, { sensitivity: 'base' })
    || Number(left.id || 0) - Number(right.id || 0);
}

function currentContact() {
  const records = activeContactView === 'phone' ? phoneContactRecords : contactRecords;
  return records.find((contact) => contact.id === selectedContactId) || null;
}

function markContactsDirty() {
  if (activeContactView !== 'local') return;
  const contact = currentContact();
  if (contact) dirtyContactIds.add(String(contact.id));
  contactsDirty = dirtyContactIds.size > 0;
  $('ct-save').disabled = !contactsDirty;
  const formSave = $('ct-editor')?.querySelector('.contact-form-save');
  if (formSave) formSave.disabled = !contact || !contactIsDirty(contact);
  const formSync = $('ct-editor')?.querySelector('.contact-form-sync');
  if (formSync) formSync.disabled = !phoneContactsLoaded;
  $('ct-subtitle').textContent = 'Unsaved local changes — save before exporting.';
  renderContactList();
  if (contact) $('ct-title').textContent = contactName(contact);
}

function contactIsDirty(contact) {
  return dirtyContactIds.has(String(contact.id));
}

function renderContactList() {
  const list = $('ct-list');
  list.textContent = '';
  const records = activeContactView === 'phone' ? phoneContactRecords : contactRecords;
  const query = contactSearch.trim().toLocaleLowerCase();
  const filtered = [...records].sort(compareContacts).filter((contact) => {
    if (!query) return true;
    return JSON.stringify(contact).toLocaleLowerCase().includes(query);
  });
  if (!filtered.length) {
    list.append(el('span', 'hint', records.length ? 'No contacts match that search.' : 'No contacts loaded yet.'));
  }
  filtered.forEach((contact) => {
    const item = el('div', 'contact-list-item');
    item.classList.toggle('active', contact.id === selectedContactId);
    const name = contactName(contact);
    const avatar = el('span', 'contact-avatar', name.slice(0, 1).toUpperCase());
    const copy = el('span', 'contact-list-copy');
    copy.append(el('div', 'contact-list-name', name), el('div', 'contact-list-detail', contactDetail(contact)));
    const select = el('button', 'contact-list-select');
    select.type = 'button';
    select.append(avatar, copy);
    select.onclick = () => {
      selectedContactId = contact.id;
      renderContactList();
      renderContactEditor();
    };
    item.append(select);
    if (activeContactView === 'local' || activeContactView === 'phone') {
      const remove = el('button', 'contact-list-delete', '×');
      remove.type = 'button';
      const phone = activeContactView === 'phone';
      remove.title = phone ? `Delete ${name} from the iPhone` : `Delete ${name} locally`;
      remove.setAttribute('aria-label', phone ? `Delete ${name} from the iPhone` : `Delete ${name} locally`);
      remove.onclick = (event) => {
        event.stopPropagation();
        void busy(remove, () => phone ? deletePhoneContact(contact) : deleteLocalContact(contact), {
          label: phone ? 'Deleting phone contact' : 'Deleting contact',
        });
      };
      item.append(remove);
    }
    list.append(item);
  });
  $('ct-count').textContent = `${records.length} contact${records.length === 1 ? '' : 's'}`;
}

function textInput(label, key, value, className = '') {
  const field = el('div', `contact-field${className ? ` ${className}` : ''}`);
  const labelNode = el('label', null, label);
  const input = document.createElement('input');
  input.type = 'text';
  input.value = value || '';
  input.disabled = activeContactView === 'phone';
  input.oninput = () => {
    const contact = currentContact();
    if (!contact) return;
    contact[key] = input.value;
    markContactsDirty();
  };
  field.append(labelNode, input);
  return field;
}

function entrySection(title, kind, property) {
  const contact = currentContact();
  const section = el('section', 'contact-section');
  const head = el('div', 'contact-section-head');
  head.append(el('h3', null, title));
  const add = el('button', 'ghost', `+ Add ${title.toLowerCase()}`);
  add.type = 'button';
  add.hidden = activeContactView === 'phone';
  add.onclick = () => {
    contact.entries.push({ kind, property, label: 'other', value: '' });
    markContactsDirty();
    renderContactEditor();
  };
  head.append(add);
  const rows = el('div', 'contact-entry-list');
  const entries = contact.entries.filter((entry) => entry.kind === kind);
  if (!entries.length) rows.append(el('span', 'hint', `No ${title.toLowerCase()} fields.`));
  entries.forEach((entry) => {
    const row = el('div', 'contact-entry-row');
    const label = document.createElement('input');
    label.type = 'text';
    label.placeholder = 'Label';
    label.value = entry.label || 'other';
    label.disabled = activeContactView === 'phone';
    label.oninput = () => { entry.label = label.value; markContactsDirty(); };
    const value = document.createElement('input');
    value.type = 'text';
    value.placeholder = title;
    value.value = entry.value || '';
    value.disabled = activeContactView === 'phone';
    value.oninput = () => { entry.value = value.value; markContactsDirty(); };
    const remove = el('button', 'ghost contact-remove', 'Remove');
    remove.type = 'button';
    remove.hidden = activeContactView === 'phone';
    remove.onclick = () => {
      const index = contact.entries.indexOf(entry);
      if (index >= 0) contact.entries.splice(index, 1);
      markContactsDirty();
      renderContactEditor();
    };
    row.append(label, value, remove);
    rows.append(row);
  });
  section.append(head, rows);
  return section;
}

function renderContactEditor() {
  const editor = $('ct-editor');
  editor.textContent = '';
  const isExport = activeContactView === 'export';
  $('ct-layout').classList.toggle('export-view', isExport);
  $('ct-export-panel').hidden = !isExport;
  editor.hidden = isExport;
  $('ct-delete').hidden = true;
  $('ct-delete').disabled = true;
  $('ct-save').hidden = true;
  $('ct-save').disabled = true;
  if (isExport) {
    $('ct-title').textContent = 'Export contacts';
    $('ct-subtitle').textContent = 'Export the Local workspace for Thunderbird, Mailcraft, or another address book.';
    $('ct-new').disabled = true;
    return;
  }
  if (activeContactView === 'sync') {
    renderContactSync(editor);
    return;
  }
  const contact = currentContact();
  if (!contact) {
    editor.append(el('div', 'contact-empty-state', 'Refresh from the iPhone or import a vCard/CSV file to begin.'));
    $('ct-title').textContent = 'No contact selected';
    $('ct-delete').disabled = true;
    return;
  }
  $('ct-title').textContent = contactName(contact);
  const identity = el('section', 'contact-section');
  const identityHead = el('div', 'contact-section-head');
  identityHead.append(el('h3', null, 'Identity'));
  if (activeContactView === 'local') {
    const save = el('button', 'act contact-form-save', 'Save contact');
    save.type = 'button';
    save.disabled = !contactIsDirty(contact);
    save.onclick = () => busy(save, () => saveLocalContact(contact), { label: 'Saving contact' });
    const sync = el('button', 'ghost contact-form-sync', 'Sync to iPhone');
    sync.type = 'button';
    sync.disabled = !phoneContactsLoaded;
    sync.title = phoneContactsLoaded
      ? 'Save this Local contact and send only it to the iPhone'
      : 'Refresh the iPhone contacts before syncing this contact';
    sync.onclick = () => {
      const row = contactSyncRows().find((candidate) => candidate.local
        && String(candidate.local.id) === String(contact.id));
      if (row) void applyLocalChangesToPhone(sync, [row], contact.id);
    };
    identityHead.append(save, sync);
  } else if (activeContactView === 'phone') {
    const remove = el('button', 'danger contact-form-phone-delete', 'Delete from iPhone');
    remove.type = 'button';
    remove.onclick = () => busy(remove, () => deletePhoneContact(contact), { label: 'Deleting phone contact' });
    identityHead.append(remove);
  }
  identity.append(identityHead);
  const nameGrid = el('div', 'contact-name-grid');
  [
    ['Prefix', 'prefix', 'compact'],
    ['First name', 'first', ''],
    ['Middle name', 'middle', ''],
    ['Last name', 'last', ''],
  ].forEach(([label, key, className]) => nameGrid.append(textInput(label, key, contact[key], className)));
  identity.append(nameGrid);
  const identityGrid = el('div', 'contact-field-grid');
  [
    ['Suffix', 'suffix'], ['Nickname', 'nickname'],
    ['Organization', 'organization'], ['Department', 'department'], ['Job title', 'job_title'],
    ['Birthday', 'birthday'], ['Phonetic first', 'phonetic_first'], ['Phonetic last', 'phonetic_last'],
  ].forEach(([label, key]) => identityGrid.append(textInput(label, key, contact[key])));
  identity.append(identityGrid);
  editor.append(identity);
  editor.append(entrySection('Phone', 'phone', 3));
  editor.append(entrySection('Email', 'email', 4));
  editor.append(entrySection('Address', 'address', 22));
  editor.append(entrySection('URL', 'url', 5));

  const notes = el('section', 'contact-section');
  const noteHead = el('div', 'contact-section-head');
  noteHead.append(el('h3', null, 'Notes'));
  notes.append(noteHead);
  const noteField = el('div', 'contact-field');
  const note = document.createElement('textarea');
  note.value = contact.note || '';
  note.placeholder = 'Notes';
  note.oninput = () => { contact.note = note.value; markContactsDirty(); };
  noteField.append(note);
  notes.append(noteField);
  editor.append(notes);

  if (activeContactView === 'phone') {
    const extras = el('section', 'contact-section');
    const extraHead = el('div', 'contact-section-head');
    extraHead.append(el('h3', null, 'Other iPhone fields'));
    extras.append(extraHead);
    if (!contact.extra_fields?.length) {
      extras.append(el('span', 'hint', 'No additional fields were present in the phone database.'));
    } else {
      contact.extra_fields.forEach((field) => {
        const row = el('div', 'contact-extra-row');
        const name = document.createElement('input');
        name.value = field.name;
        name.readOnly = true;
        const value = document.createElement('input');
        value.value = field.value || '';
        value.disabled = true;
        row.append(name, value);
        extras.append(row);
      });
    }
    editor.append(extras);
  }
  $('ct-new').disabled = activeContactView === 'phone';
}

function contactSearchText(contact) {
  const emails = contact.entries?.filter((entry) => entry.kind === 'email').map((entry) => entry.value).filter(Boolean) || [];
  const phones = contact.entries?.filter((entry) => entry.kind === 'phone').map((entry) => entry.value).filter(Boolean) || [];
  const name = contactName(contact);
  return [
    ...emails.map((email) => `email:${email.trim().toLocaleLowerCase()}`),
    ...phones.map((phone) => `phone:${phone.replace(/\D/g, '')}`),
    name && `name:${name.trim().toLocaleLowerCase()}`,
  ]
    .filter(Boolean);
}

function contactKey(contact) {
  const keys = contactSearchText(contact);
  return keys.find((key) => key.startsWith('email:') && key.length > 6)
    || keys.find((key) => key.startsWith('phone:') && key.length > 6)
    || keys.find((key) => key.startsWith('name:') && key.length > 5)
    || `id:${contact.id}`;
}

function contactIdentity(contact) {
  const keys = contactSearchText(contact);
  return {
    uid: contact.extra_fields?.find((field) => field.name?.trim().toLocaleLowerCase() === 'uid')?.value?.trim().toLocaleLowerCase() || '',
    emails: keys.filter((key) => key.startsWith('email:') && key.length > 6),
    phones: keys.filter((key) => key.startsWith('phone:') && key.length > 6),
    phoneEntries: (contact.entries || [])
      .filter((entry) => entry.kind === 'phone' && String(entry.value || '').replace(/\D/g, ''))
      .map((entry) => ({
        number: String(entry.value || '').replace(/\D/g, ''),
        label: String(entry.label || 'other').trim().toLocaleLowerCase(),
      })),
    name: keys.find((key) => key.startsWith('name:')) || '',
    organization: contact.organization?.trim().toLocaleLowerCase() || '',
  };
}

function normalizedContactName(contact) {
  return contactName(contact)
    .normalize('NFKD')
    .toLocaleLowerCase()
    .replace(/[^\p{L}\p{N}]/gu, '');
}

function isMobilePhoneLabel(label) {
  return /^(iphone|mobile|cell|cellular|mobile phone)$/.test(label.trim().toLocaleLowerCase());
}

function isShareableHomePhoneLabel(label) {
  return /^(home|home phone|landline|residential)$/.test(label.trim().toLocaleLowerCase());
}

function sharedPhoneMatchType(left, right) {
  const matches = left.phoneEntries.flatMap((leftEntry) => right.phoneEntries
    .filter((rightEntry) => leftEntry.number === rightEntry.number)
    .map((rightEntry) => ({ left: leftEntry, right: rightEntry })));
  if (!matches.length) return null;
  if (matches.some(({ left: entry, right: other }) => isMobilePhoneLabel(entry.label) || isMobilePhoneLabel(other.label))) {
    return 'mobile';
  }
  if (matches.every(({ left: entry, right: other }) => isShareableHomePhoneLabel(entry.label)
    && isShareableHomePhoneLabel(other.label))) {
    return 'home';
  }
  return 'phone';
}

function sharedContactSignals(left, right) {
  const a = contactIdentity(left);
  const b = contactIdentity(right);
  const signals = [];
  if (a.uid && b.uid && a.uid === b.uid) signals.push('same UID');
  if (a.emails.some((value) => b.emails.includes(value))) signals.push('same email');
  const phoneMatchType = sharedPhoneMatchType(a, b);
  if (phoneMatchType === 'mobile') signals.push('same mobile number');
  if (phoneMatchType === 'phone') signals.push('same phone number');
  if (a.name && b.name && a.name === b.name) signals.push(
    a.organization && b.organization && a.organization === b.organization
      ? 'same name and organization'
      : 'same name',
  );
  return signals;
}

function contactDuplicateGroups(records, side) {
  const pairKey = (left, right) => `${Math.min(left, right)}:${Math.max(left, right)}`;
  const makeUnionFind = () => {
    const parents = records.map((_, index) => index);
    const find = (index) => {
      let root = index;
      while (parents[root] !== root) root = parents[root];
      while (parents[index] !== index) {
        const next = parents[index];
        parents[index] = root;
        index = next;
      }
      return root;
    };
    return {
      find,
      union: (left, right) => {
        const a = find(left);
        const b = find(right);
        if (a !== b) parents[b] = a;
      },
    };
  };
  const pairSignals = new Map();
  const highPairs = new Set();
  const high = makeUnionFind();
  const possibleNames = makeUnionFind();
  const possiblePhonePairs = [];
  for (let left = 0; left < records.length; left += 1) {
    for (let right = left + 1; right < records.length; right += 1) {
      const signals = sharedContactSignals(records[left], records[right]);
      if (!signals.length) continue;
      const key = pairKey(left, right);
      pairSignals.set(key, signals);
      const sameName = normalizedContactName(records[left]) === normalizedContactName(records[right]);
      const strong = signals.includes('same UID')
        || signals.includes('same email')
        || (signals.some((signal) => signal === 'same mobile number' || signal === 'same phone number') && sameName);
      if (strong) {
        highPairs.add(key);
        high.union(left, right);
      } else {
        if (signals.some((signal) => signal.startsWith('same name'))) {
          possibleNames.union(left, right);
        }
        if (signals.some((signal) => signal === 'same mobile number' || signal === 'same phone number')) {
          possiblePhonePairs.push([left, right]);
        }
      }
    }
  }
  const buildGroup = (members, confidence) => {
    const signals = [];
    for (let left = 0; left < members.length; left += 1) {
      for (let right = left + 1; right < members.length; right += 1) {
        (pairSignals.get(pairKey(members[left].index, members[right].index)) || []).forEach((signal) => {
          if (!signals.includes(signal)) signals.push(signal);
        });
      }
    }
    return {
      id: `${side}:${members.map(({ contact }) => contact.id).sort((a, b) => Number(a) - Number(b)).join(',')}`,
      side,
      members,
      signals,
      confidence,
      name: contactName(members[0].contact),
    };
  };
  const groupsFrom = (unionFind, confidence) => {
    const grouped = new Map();
    records.forEach((contact, index) => {
      const root = unionFind.find(index);
      if (!grouped.has(root)) grouped.set(root, []);
      grouped.get(root).push({ contact, index });
    });
    return [...grouped.values()]
      .filter((members) => members.length > 1)
      .map((members) => buildGroup(members, confidence));
  };
  const groups = groupsFrom(high, 'high');
  const highMemberPairs = new Set();
  groups.forEach((group) => {
    for (let left = 0; left < group.members.length; left += 1) {
      for (let right = left + 1; right < group.members.length; right += 1) {
        highMemberPairs.add(pairKey(group.members[left].index, group.members[right].index));
      }
    }
  });
  const possible = groupsFrom(possibleNames, 'review');
  possiblePhonePairs.forEach(([left, right]) => {
    const key = pairKey(left, right);
    if (highPairs.has(key) || highMemberPairs.has(key)) return;
    possible.push(buildGroup([{ contact: records[left], index: left }, { contact: records[right], index: right }], 'review'));
  });
  return [...groups, ...possible];
}

function duplicateReviewReason(group) {
  const sameName = group.signals.some((signal) => signal.startsWith('same name'));
  const sameMobile = group.signals.includes('same mobile number');
  const samePhone = group.signals.includes('same phone number');
  if (group.signals.includes('same UID')) return 'Same device UID';
  if (group.signals.includes('same email')) return 'Same email address';
  if (sameName && sameMobile) return 'Same name and mobile number';
  if (sameName && samePhone) return 'Same name and phone number';
  if (sameMobile) return 'Shared mobile number';
  if (samePhone) return 'Shared phone number';
  if (sameName) return 'Same name only';
  return group.signals.join(' · ') || 'Matching contact details';
}

function duplicateReviewExplanation(group) {
  const sameName = group.signals.some((signal) => signal.startsWith('same name'));
  const sameMobile = group.signals.includes('same mobile number');
  const samePhone = group.signals.includes('same phone number');
  if (group.confidence === 'high') {
    return 'These records have strong evidence in common. Choose the copy to keep before removing the other one.';
  }
  if (sameMobile && !sameName) {
    return 'Different names share this mobile number. Review it carefully; unlike a shared Home number, a mobile number is usually personal.';
  }
  if (samePhone && !sameName) {
    return 'Different names share this non-Home phone number. It may be a work or shared number—not necessarily a duplicate.';
  }
  if (sameName && !samePhone) {
    return 'The names match, but there is no shared phone or email evidence. They may be different people.';
  }
  return 'This is an informational warning only. Review the fields and keep the records separate unless you confirm they are the same person.';
}

function mergedLocalContact(records) {
  const fields = ['first', 'last', 'middle', 'prefix', 'suffix', 'nickname', 'organization', 'department', 'job_title', 'birthday', 'phonetic_first', 'phonetic_middle', 'phonetic_last', 'note'];
  const ordered = [...records].sort((left, right) => {
    const completeness = (contact) => fields.reduce((count, field) => count + (contact[field]?.trim() ? 1 : 0), 0) + (contact.entries?.length || 0);
    return completeness(right) - completeness(left) || Number(left.id) - Number(right.id);
  });
  const merged = JSON.parse(JSON.stringify(ordered[0]));
  fields.forEach((field) => {
    if (!merged[field]?.trim()) {
      const value = ordered.find((contact) => contact[field]?.trim())?.[field];
      if (value) merged[field] = value;
    }
  });
  const entryKeys = new Set();
  merged.entries = ordered.flatMap((contact) => contact.entries || []).filter((entry) => {
    const key = `${entry.kind}:${entry.label || ''}:${String(entry.value || '').replace(/\s+/g, '').toLocaleLowerCase()}`;
    if (entryKeys.has(key)) return false;
    entryKeys.add(key);
    return true;
  });
  const extraKeys = new Set();
  merged.extra_fields = ordered.flatMap((contact) => contact.extra_fields || []).filter((field) => {
    const key = `${field.name}:${field.value}`.toLocaleLowerCase();
    if (extraKeys.has(key)) return false;
    extraKeys.add(key);
    return true;
  });
  merged.id = Math.min(...records.map((contact) => Number(contact.id)).filter(Number.isFinite));
  return merged;
}

async function mergeLocalDuplicateGroup(group, button) {
  if (group.side !== 'Local' || group.confidence !== 'high') return;
  const records = group.members.map(({ contact }) => contact);
  if (!await themedConfirm(`Merge ${records.length} Local copies of ${group.name}? Their populated fields will be combined and duplicate values removed.`, {
    title: 'Merge duplicate contacts', confirmLabel: 'Merge contacts',
  })) return;
  await busy(button, async () => {
    const ids = new Set(records.map((contact) => Number(contact.id)));
    const merged = mergedLocalContact(records);
    contactRecords = contactRecords.filter((contact) => !ids.has(Number(contact.id)));
    contactRecords.push(merged);
    contactRecords.sort(compareContacts);
    await core.invoke('contacts_save', { dir: contactsDir, contacts: contactRecords });
    dirtyContactIds.clear();
    contactsDirty = false;
    selectedContactId = merged.id;
    toast(`Merged ${records.length} Local copies of ${group.name}.`);
    renderContactList();
    renderContactEditor();
  }, { label: 'Merging Local contacts' });
}

function contactMatchScore(local, phone) {
  const left = contactIdentity(local);
  const right = contactIdentity(phone);
  if (left.uid && right.uid && left.uid === right.uid) return 100;
  if (left.emails.some((value) => right.emails.includes(value))) return 80;
  const namesMatch = normalizedContactName(local) === normalizedContactName(phone);
  const phoneMatchType = sharedPhoneMatchType(left, right);
  if (phoneMatchType === 'home' && !namesMatch) return 0;
  if (phoneMatchType && namesMatch) return 95;
  if (phoneMatchType === 'mobile' || phoneMatchType === 'phone') return 70;
  if (namesMatch) return 60;
  // Numeric IDs are not stable across Thunderbird imports and iPhone
  // snapshots. Never use an ID collision to pair two unrelated people.
  return 0;
}

function isWritableContactExtraField(field) {
  const name = String(field?.name || '').trim().toLocaleLowerCase();
  return name === 'company name' || name === 'notes';
}

function contactFingerprint(contact) {
  const copy = {
    ...contact,
    id: 0,
    extra_fields: [...(contact.extra_fields || [])]
      .filter(isWritableContactExtraField)
      .sort((a, b) => `${a.name}:${a.value}`.localeCompare(`${b.name}:${b.value}`)),
    entries: [...(contact.entries || [])].sort((a, b) => `${a.kind}:${a.label}:${a.value}`.localeCompare(`${b.kind}:${b.label}:${b.value}`)),
  };
  return JSON.stringify(copy);
}

function isContactWriteFinalizationFailure(error) {
  const text = String(error?.message || error || '').toLocaleLowerCase();
  return text.includes('finish the iphone contacts write session')
    && (text.includes('device socket') || text.includes('unexpected-eof') || text.includes('unexpected eof'));
}

async function verifySingleContactWrite(change) {
  const expected = change.updated[0] || change.added[0];
  if (!expected) return false;
  const snapshot = await core.invoke('contacts_list', { dir: contactsDir });
  phoneContactRecords = snapshot;
  phoneContactsLoaded = true;
  const actual = change.updated.length
    ? snapshot.find((contact) => Number(contact.id) === Number(expected.id))
    : snapshot.find((contact) => contactMatchScore(expected, contact) > 0
      && contactFingerprint({ ...expected, id: contact.id }) === contactFingerprint(contact));
  // An existing id only proves that the old record is still present. For an
  // update, compare writable fields too; otherwise an unchanged stale record
  // is incorrectly reported as "Verified" after a dropped write ack.
  return Boolean(actual
    && contactFingerprint({ ...expected, id: actual.id }) === contactFingerprint(actual));
}

function contactSyncRows() {
  const duplicateIds = (records, side) => new Set(
    contactDuplicateGroups(records, side)
      .filter((group) => group.confidence === 'high')
      .flatMap((group) => group.members.map(({ contact }) => String(contact.id))),
  );
  const duplicateLocal = duplicateIds(contactRecords, 'Local');
  const duplicatePhone = duplicateIds(phoneContactRecords, 'iPhone');
  const remaining = new Set(phoneContactRecords.map((_, index) => index));
  const rows = [];

  contactRecords.forEach((local) => {
    const candidates = [...remaining]
      .map((index) => ({ index, score: contactMatchScore(local, phoneContactRecords[index]) }))
      .filter((candidate) => candidate.score > 0)
      .sort((a, b) => b.score - a.score);
    const best = candidates[0];
    const tied = best && candidates.filter((candidate) => candidate.score === best.score);
    if (!best || tied.length > 1) {
      rows.push({
        key: contactKey(local),
        local,
        phone: null,
        state: duplicateLocal.has(String(local.id)) ? 'duplicate' : 'local-only',
      });
      return;
    }
    remaining.delete(best.index);
    const phone = phoneContactRecords[best.index];
    const duplicate = duplicateLocal.has(String(local.id)) || duplicatePhone.has(String(phone.id));
    rows.push({
      key: contactKey(local),
      local,
      phone,
      state: duplicate
        ? 'duplicate'
        : contactFingerprint(local) === contactFingerprint(phone) ? 'matched' : 'changed',
    });
  });

  for (const index of remaining) {
    const phone = phoneContactRecords[index];
    rows.push({
      key: contactKey(phone),
      local: null,
      phone,
      state: duplicatePhone.has(String(phone.id)) ? 'duplicate' : 'phone-only',
    });
  }
  return rows.sort((a, b) => compareContacts(a.local || a.phone, b.local || b.phone));
}

function localPhoneEdits(rows) {
  return {
    added: rows
      .filter((row) => row.state === 'local-only')
      .map((row) => ({ ...JSON.parse(JSON.stringify(row.local)), id: 0 })),
    updated: rows
      .filter((row) => row.state === 'changed')
      .map((row) => ({ ...JSON.parse(JSON.stringify(row.local)), id: Number(row.phone.id) })),
    deleted: [],
  };
}

function applyContactEdits(edits) {
  return core.invoke('contacts_apply', { edits, dir: contactsDir });
}

function contactChangesFromEdits(edits) {
  return [
    ...edits.added.map((contact) => ({ added: [contact], updated: [], deleted: [] })),
    ...edits.updated.map((contact) => ({ added: [], updated: [contact], deleted: [] })),
  ];
}

async function applyContactChangesIndividually(progress, changes, startIndex = 0) {
  for (let index = 0; index < changes.length; index += 1) {
    const change = changes[index];
    const contact = change.added[0] || change.updated[0];
    const progressIndex = startIndex + index;
    const name = contactName(contact);
    startContactSyncProgressEntry(progress, progressIndex, `Writing ${name} to the iPhone…`);
    setContactSyncProgressPhase(progress, `Writing ${name} (${index + 1} of ${changes.length}) to the iPhone…`);
    progress.current.textContent = 'The iPhone is processing this contact change…';
    try {
      await applyContactEdits(change);
      completeContactSyncProgressEntry(progress, progressIndex);
      setContactSyncProgressEntryState(progress, progressIndex, 'Written');
    } catch (error) {
      if (isContactWriteFinalizationFailure(error)) {
        setContactSyncProgressPhase(progress, `Verifying whether ${name} reached the iPhone…`);
        try {
          if (await verifySingleContactWrite(change)) {
            const item = progress.rowStates[progressIndex];
            completeContactSyncProgressEntry(progress, progressIndex);
            if (item) item.state.textContent = 'Verified';
            continue;
          }
        } catch (_) {
          // Preserve the original write-session error below.
        }
      }
      setContactSyncProgressPhase(progress, `Writing ${name} to the iPhone…`);
      throw error;
    }
  }
}

async function checkPhoneReadyForContactWrite() {
  try {
    const snapshot = await core.invoke('contacts_list', { dir: contactsDir });
    phoneContactRecords = snapshot;
    phoneContactsLoaded = true;
    return null;
  } catch (error) {
    // The caller owns the progress dialog. Returning the original error keeps
    // the failing stage and MobileSync detail in that dialog instead of
    // replacing it with the unhelpful phrase "readiness check failed".
    return String(error?.message || error || 'The iPhone readiness check failed.');
  }
}

function openContactSyncProgress(title, entries) {
  const back = el('div', 'dlg-back contact-sync-progress-back');
  const card = el('div', 'dlg contact-sync-progress-dialog');
  card.setAttribute('role', 'dialog');
  card.setAttribute('aria-modal', 'true');
  const heading = el('h2', 'contact-sync-progress-title', title);
  const phase = el('p', 'hint contact-sync-progress-phase', 'Preparing contact sync…');
  const count = el('span', 'sync-count', `0 of ${entries.length} contacts`);
  const track = el('div', 'progress-track contact-sync-progress-track');
  const fill = el('div', 'progress-fill');
  track.append(fill);
  const current = el('p', 'hint contact-sync-progress-current', 'Waiting to start…');
  const failure = el('div', 'contact-sync-progress-failure');
  failure.hidden = true;
  const list = el('div', 'contact-sync-progress-list');
  const rowStates = entries.map((entry) => {
    const row = el('div', 'contact-sync-progress-row');
    row.append(
      el('div', 'contact-sync-progress-name', entry.name),
      el('div', 'contact-sync-progress-direction', entry.direction),
      el('div', 'contact-sync-progress-state', 'Queued'),
    );
    list.append(row);
    return { row, state: row.lastElementChild, done: false };
  });
  const close = el('button', 'ghost', 'Close');
  close.type = 'button';
  close.disabled = true;
  const actions = el('div', 'row dlg-row contact-sync-progress-actions');
  actions.append(close);
  card.append(heading, phase, count, track, current, failure, list, actions);
  back.append(card);
  document.body.append(back);

  const progress = {
    back, card, heading, phase, count, fill, current, failure, rowStates, close,
    total: entries.length, done: 0, activeIndex: null, stage: phase.textContent,
  };
  const dismiss = () => {
    progress.back.remove();
  };
  close.onclick = dismiss;
  back.onmousedown = (event) => {
    if (event.target === back && !close.disabled) dismiss();
  };
  return progress;
}

function setContactSyncProgressPhase(progress, text) {
  if (!progress) return;
  progress.stage = text;
  progress.phase.textContent = text;
}

function startContactSyncProgressEntry(progress, index, text) {
  const item = progress?.rowStates[index];
  if (!item) return;
  item.row.classList.add('active');
  item.state.textContent = 'Working…';
  progress.activeIndex = index;
  progress.current.textContent = text || `Processing ${item.row.firstElementChild.textContent}…`;
}

function completeContactSyncProgressEntry(progress, index) {
  const item = progress?.rowStates[index];
  if (!item || item.done) return;
  item.done = true;
  item.row.classList.remove('active');
  item.row.classList.add('complete');
  item.state.textContent = 'Complete';
  progress.done += 1;
  progress.count.textContent = `${progress.done} of ${progress.total} contacts`;
  progress.fill.style.width = `${progress.total ? Math.round((progress.done / progress.total) * 100) : 100}%`;
}

function setContactSyncProgressEntryState(progress, index, state) {
  const item = progress?.rowStates[index];
  if (!item) return;
  item.state.textContent = state;
}

function describeContactSyncFailure(error, progress) {
  const technical = String(error?.message || error || 'Unknown error')
    .replace(/^Error:\s*/i, '').trim() || 'Unknown error';
  const lower = technical.toLocaleLowerCase();
  const stage = progress?.stage || 'contact sync';
  let reason = 'The contact sync stopped unexpectedly.';
  let action = 'Review the technical details below, then try the sync again.';

  if (lower.includes('deleting contacts over mobilesync') || lower.includes('nothing was applied')) {
    reason = 'The active iPhoneMagic CLI rejected a phone-contact deletion.';
    action = 'Restart iPhoneMagic so it uses the current CLI build. Normal two-way sync does not delete phone contacts; deletion must be explicitly confirmed from Phone or Duplicate review.';
  } else if (lower.includes('duplicate')) {
    reason = 'High-confidence duplicate contacts were found.';
    action = 'Open Sync review, decide which records are genuine, and resolve the duplicate group before syncing.';
  } else if (lower.includes('timed out')) {
    if (stage.toLocaleLowerCase().includes('verif')) {
      reason = 'The contact write completed, but the iPhone read-back timed out.';
      action = 'Do not repeat the write yet. Refresh the Phone view after the device settles, then check Bruce’s fields before retrying.';
    } else {
      reason = 'The iPhone did not finish the contact operation before the timeout.';
      action = 'Keep the iPhone unlocked, awake, trusted, and connected by USB, then try again.';
    }
  } else if (lower.includes('verification failed') || lower.includes('read-back')) {
    reason = 'The iPhone accepted the session, but the requested contact fields were not confirmed.';
    action = 'Refresh the Phone view and review the returned contact before trying the write again.';
  } else if (lower.includes('finish the iphone contacts write session')
    && (lower.includes('device socket') || lower.includes('unexpected-eof') || lower.includes('unexpected eof'))) {
    reason = 'The iPhone closed the session before confirming the final contact commit.';
    action = 'Refresh the Phone view before retrying. The write batches were sent, but the final commit acknowledgement was not received, so the result must be verified first.';
  } else if (lower.includes('unexpected-eof') || lower.includes('unexpected eof')
    || lower.includes('device socket') || lower.includes('close_notify')
    || lower.includes('connection closed')) {
    reason = 'The iPhone closed the contact sync connection.';
    action = 'Unlock the iPhone and keep it awake and connected. If it asks for trust or a passcode, complete that on the iPhone, then try again.';
  } else if (lower.includes('passcode') || lower.includes('trust')) {
    reason = 'The iPhone requires an unlocked and trusted sync session.';
    action = 'Enter the passcode on the iPhone itself, accept Trust if prompted, keep it awake, and try again.';
  } else if (lower.includes('invalid args') || lower.includes('missing required key')) {
    reason = 'iPhoneMagic sent an invalid contact-sync request.';
    action = 'This is an application error rather than a phone-lock error. Keep the technical details when reporting it.';
  } else if (lower.includes('no space') || lower.includes('free disk space')) {
    reason = 'There is not enough free space to complete the contact operation.';
    action = 'Free space on the computer and/or iPhone, then try again.';
  } else if (stage.toLocaleLowerCase().includes('local address book')) {
    reason = 'The Local address book could not be saved.';
    action = 'Check that the configured Contacts folder is writable, then try again.';
  } else if (stage.toLocaleLowerCase().includes('refreshing the final')) {
    reason = 'The changes may have been written, but the final iPhone refresh failed.';
    action = 'Do not repeat the write immediately. Refresh the Phone view first to check whether the changes arrived.';
  }

  return { reason, action, technical, stage };
}

function finishContactSyncProgress(progress, message, success = true, failureInfo = null) {
  if (!progress) return;
  const failure = success ? null : (failureInfo || describeContactSyncFailure(message, progress));
  if (success) {
    progress.rowStates.forEach((item, index) => {
      if (!item.done) completeContactSyncProgressEntry(progress, index);
    });
    progress.heading.textContent = 'Successfully synced contacts';
    progress.card.classList.add('complete');
  } else {
    progress.heading.textContent = 'Contact sync stopped';
    progress.card.classList.add('error');
    if (progress.activeIndex !== null) {
      const item = progress.rowStates[progress.activeIndex];
      if (item) {
        item.row.classList.remove('active');
        item.row.classList.remove('complete');
        item.row.classList.add('error');
        item.state.textContent = item.done ? 'Unverified' : 'Failed';
      }
    }
    progress.failure.hidden = false;
    progress.failure.replaceChildren(
      el('strong', null, failure.reason),
      el('p', null, `${failure.action} Failed during: ${failure.stage}`),
    );
    if (failure.technical && failure.technical !== failure.reason) {
      const technical = el('details', 'contact-sync-progress-technical');
      technical.append(
        el('summary', null, 'Technical details'),
        el('pre', null, failure.technical.slice(0, 4000)),
      );
      progress.failure.append(technical);
    }
  }
  progress.phase.textContent = success ? message : failure.reason;
  progress.current.textContent = success ? 'All requested contact changes have been processed.' : failure.action;
  progress.close.disabled = false;
  progress.close.focus();
}

async function verifyContactWrites(changes) {
  if (!changes.length) return;
  const snapshot = await core.invoke('contacts_list', { dir: contactsDir });
  phoneContactRecords = snapshot;
  phoneContactsLoaded = true;
  const mismatches = [];
  for (const change of changes) {
    const expected = change.updated[0] || change.added[0];
    if (!expected) continue;
    const actual = change.updated.length
      ? snapshot.find((contact) => Number(contact.id) === Number(expected.id))
      : snapshot.find((contact) => contactMatchScore(expected, contact) > 0);
    if (!actual || contactFingerprint({ ...expected, id: actual.id }) !== contactFingerprint(actual)) {
      mismatches.push(contactName(expected));
    }
  }
  if (mismatches.length) {
    throw new Error(`The iPhone write session completed, but verification failed for: ${mismatches.join(', ')}. The phone returned different contact fields.`);
  }
}

function markContactWritesVerified(progress, changes, startIndex = 0) {
  changes.forEach((_, index) => {
    setContactSyncProgressEntryState(progress, startIndex + index, 'Verified');
  });
}

function addPhoneOnlyRowsToLocal(rows) {
  const phoneOnly = rows.filter((row) => row.state === 'phone-only');
  if (!phoneOnly.length) return 0;
  const nextId = contactRecords.reduce((max, contact) => Math.max(max, Number(contact.id) || 0), 0) + 1;
  phoneOnly.forEach((row, offset) => {
    const copy = JSON.parse(JSON.stringify(row.phone));
    copy.id = nextId + offset;
    contactRecords.push(copy);
  });
  dirtyContactIds = new Set(contactRecords.map((contact) => String(contact.id)));
  contactsDirty = true;
  return phoneOnly.length;
}

async function applyPhoneChangesToLocal(button, rows) {
  if (!contactsDir) { await themedAlert('Choose a Contacts folder in Settings first.', { title: 'Contacts folder required' }); return; }
  if (!phoneContactsLoaded) { await themedAlert('Refresh the iPhone contacts first so the sync has a current phone snapshot.', { title: 'iPhone contacts required' }); return; }
  if (rows.some((row) => row.state === 'duplicate')) {
    await themedAlert('Resolve high-confidence duplicate contacts in the Sync review before copying iPhone contacts into Local.', {
      title: 'Duplicate contacts need review', kind: 'error',
    });
    return;
  }
  const changed = rows.filter((row) => row.state === 'phone-only' || row.state === 'changed');
  if (!changed.length) { toast('The iPhone has no new or changed contacts for Local.'); return; }
  if (contactsDirty && !await themedConfirm('Discard unsaved Local contact edits before pulling the iPhone changes?', {
    title: 'Discard unsaved changes', confirmLabel: 'Discard changes', kind: 'error',
  })) return;
  if (!await themedConfirm(`Pull ${changed.length} contact${changed.length === 1 ? '' : 's'} from the iPhone into Local? Local-only contacts will be kept, and nothing will be written to the iPhone.`, {
    title: 'Sync iPhone to Local', confirmLabel: 'Start sync',
  })) return;

  await busy(button, async () => {
    const progress = openContactSyncProgress('Syncing iPhone to Local', changed.map((row) => ({
      name: contactName(row.phone || row.local),
      direction: 'iPhone → Local',
    })));
    try {
      setContactSyncProgressPhase(progress, 'Preparing the local address book…');
      if (contactsDirty) await loadLocalContacts();
      setContactSyncProgressPhase(progress, 'Checking the iPhone connection…');
      const readinessError = await checkPhoneReadyForContactWrite();
      if (readinessError) {
        finishContactSyncProgress(progress, readinessError, false);
        return;
      }
      const currentRows = contactSyncRows();
      const nextId = contactRecords.reduce((max, contact) => Math.max(max, Number(contact.id) || 0), 0) + 1;
      let progressIndex = 0;
      currentRows.filter((row) => row.state === 'phone-only').forEach((row, offset) => {
        startContactSyncProgressEntry(progress, progressIndex, `Adding ${contactName(row.phone)} to Local…`);
        const copy = JSON.parse(JSON.stringify(row.phone));
        copy.id = nextId + offset;
        contactRecords.push(copy);
        completeContactSyncProgressEntry(progress, progressIndex);
        progressIndex += 1;
      });
      currentRows.filter((row) => row.state === 'changed').forEach((row) => {
        startContactSyncProgressEntry(progress, progressIndex, `Updating ${contactName(row.phone)} in Local…`);
        const index = contactRecords.findIndex((contact) => Number(contact.id) === Number(row.local.id));
        if (index >= 0) {
          const copy = JSON.parse(JSON.stringify(row.phone));
          copy.id = row.local.id;
          contactRecords[index] = copy;
        }
        completeContactSyncProgressEntry(progress, progressIndex);
        progressIndex += 1;
      });
      setContactSyncProgressPhase(progress, 'Saving the Local address book…');
      await core.invoke('contacts_save', { dir: contactsDir, contacts: contactRecords });
      dirtyContactIds.clear();
      contactsDirty = false;
      $('ct-subtitle').textContent = 'Local refreshed from the iPhone. Review Sync for any remaining Local-only contacts.';
      const message = `Successfully pulled ${changed.length} contact${changed.length === 1 ? '' : 's'} into Local.`;
      log($('ct-out'), message);
      finishContactSyncProgress(progress, message);
      toast(`Pulled ${changed.length} contact${changed.length === 1 ? '' : 's'} into Local.`);
      renderContactList();
      renderContactEditor();
    } catch (error) {
      finishContactSyncProgress(progress, String(error), false);
      throw error;
    }
  }, { label: 'Syncing iPhone to Local', reportError: false });
}

async function syncContactsBothWays(button, rows) {
  if (!contactsDir) { await themedAlert('Choose a Contacts folder in Settings first.', { title: 'Contacts folder required' }); return; }
  if (!phoneContactsLoaded) { await themedAlert('Refresh the iPhone contacts first so the sync has a current phone snapshot.', { title: 'iPhone contacts required' }); return; }
  if (rows.some((row) => row.state === 'duplicate')) {
    await themedAlert('Resolve duplicate contacts in the Sync review before writing to the iPhone.', {
      title: 'Duplicate contacts need review', kind: 'error',
    });
    return;
  }
  const phoneOnlyCount = rows.filter((row) => row.state === 'phone-only').length;
  const edits = localPhoneEdits(rows);
  const localChangeCount = edits.added.length + edits.updated.length;
  if (!phoneOnlyCount && !localChangeCount) {
    toast('Local and iPhone contacts are already in sync for writable changes.');
    return;
  }
  const summary = [
    phoneOnlyCount ? `add ${phoneOnlyCount} phone-only contact${phoneOnlyCount === 1 ? '' : 's'} to Local` : '',
    localChangeCount ? `send ${localChangeCount} Local addition${localChangeCount === 1 ? '' : 's/changes'} to the iPhone` : '',
  ].filter(Boolean).join(' and ');
  if (!await themedConfirm(`Sync both ways: ${summary}? Phone-only contacts will be kept, not deleted. iPhoneMagic will use the loaded Phone snapshot and the write session will re-read the device before applying changes. Unlock the iPhone and keep it connected and awake.`, {
    title: 'Sync contacts both ways', confirmLabel: 'Start sync',
  })) return;

  await busy(button, async () => {
    const progressEntries = [
      ...rows.filter((row) => row.state === 'phone-only').map((row) => ({
        name: contactName(row.phone),
        direction: 'iPhone → Local',
      })),
      ...[...edits.added, ...edits.updated].map((contact) => ({
        name: contactName(contact),
        direction: 'Local → iPhone',
      })),
    ];
    const progress = openContactSyncProgress('Syncing contacts both ways', progressEntries);
    try {
      setContactSyncProgressPhase(progress, 'Preparing the local and iPhone address books…');
      if (contactsDirty) {
        await core.invoke('contacts_save', { dir: contactsDir, contacts: contactRecords });
      }
      const currentRows = contactSyncRows();
      if (currentRows.some((row) => row.state === 'duplicate')) {
        const message = 'The phone changed while the sync was being prepared. Resolve duplicate contacts, then try again.';
        finishContactSyncProgress(progress, message, false);
        await themedAlert(message, { title: 'Duplicate contacts need review', kind: 'error' });
        return;
      }
      const currentPhoneOnlyCount = currentRows.filter((row) => row.state === 'phone-only').length;
      if (currentPhoneOnlyCount) {
        setContactSyncProgressPhase(progress, 'Adding iPhone-only contacts to Local…');
        currentRows.filter((row) => row.state === 'phone-only').forEach((row, index) => {
          startContactSyncProgressEntry(progress, index, `Adding ${contactName(row.phone)} to Local…`);
          addPhoneOnlyRowsToLocal([row]);
          completeContactSyncProgressEntry(progress, index);
        });
        await core.invoke('contacts_save', { dir: contactsDir, contacts: contactRecords });
      }

      const mergedRows = contactSyncRows();
      const mergedEdits = localPhoneEdits(mergedRows);
      const contactChanges = contactChangesFromEdits(mergedEdits);
      const mergedChangeCount = contactChanges.length;
      if (mergedChangeCount) {
        await applyContactChangesIndividually(progress, contactChanges, currentPhoneOnlyCount);
        setContactSyncProgressPhase(progress, 'Verifying the written contact fields on the iPhone…');
        await verifyContactWrites(contactChanges);
        markContactWritesVerified(progress, contactChanges, currentPhoneOnlyCount);
      }

      dirtyContactIds.clear();
      contactsDirty = false;
      const message = `Successfully synced ${currentPhoneOnlyCount} phone contact${currentPhoneOnlyCount === 1 ? '' : 's'} to Local and ${mergedChangeCount} local change${mergedChangeCount === 1 ? '' : 's'} to the iPhone.`;
      log($('ct-out'), message);
      finishContactSyncProgress(progress, message);
      toast('Two-way contact sync completed.');
      renderContactList();
      renderContactEditor();
      $('ct-subtitle').textContent = `${message} Refresh Phone to verify the device snapshot.`;
    } catch (error) {
      finishContactSyncProgress(progress, String(error), false);
      throw error;
    }
  }, { label: 'Syncing both ways', reportError: false });
}

async function applyLocalChangesToPhone(button, rows, localContactId = null) {
  if (!contactsDir) { await themedAlert('Choose a Contacts folder in Settings first.', { title: 'Contacts folder required' }); return; }
  if (!phoneContactsLoaded) { await themedAlert('Refresh the iPhone contacts first so the sync has a current phone snapshot.', { title: 'iPhone contacts required' }); return; }
  if (rows.some((row) => row.state === 'duplicate')) {
    await themedAlert('Resolve duplicate contacts in the Sync review before writing to the iPhone.', {
      title: 'Duplicate contacts need review', kind: 'error',
    });
    return;
  }
  const edits = localPhoneEdits(rows);
  const total = edits.added.length + edits.updated.length;
  if (!total) { toast('The Local workspace and iPhone already match for writable changes.'); return; }
  const details = [
    edits.added.length ? `${edits.added.length} new` : '',
    edits.updated.length ? `${edits.updated.length} changed` : '',
  ].filter(Boolean).join(' and ');
  if (!await themedConfirm(`Apply ${details} contact${total === 1 ? '' : 's'} from Local to the iPhone? Existing phone-only contacts will not be deleted. iPhoneMagic will use the loaded Phone snapshot and the write session will re-read the device before applying changes. Unlock the iPhone and keep it connected and awake.`, {
    title: 'Sync Local to iPhone', confirmLabel: 'Start sync',
  })) return;

  await busy(button, async () => {
    const progress = openContactSyncProgress('Syncing Local to iPhone', [...edits.added, ...edits.updated].map((contact) => ({
      name: contactName(contact),
      direction: 'Local → iPhone',
    })));
    try {
      setContactSyncProgressPhase(progress, 'Preparing the Local address book…');
      if (contactsDirty) {
        await core.invoke('contacts_save', { dir: contactsDir, contacts: contactRecords });
        dirtyContactIds.clear();
        contactsDirty = false;
      }
      const currentRows = contactSyncRows();
      const targetRows = localContactId === null
        ? currentRows
        : currentRows.filter((row) => row.local && String(row.local.id) === String(localContactId));
      if (targetRows.some((row) => row.state === 'duplicate')) {
        const message = 'This contact is part of a duplicate group. Resolve it in Sync review before writing to the iPhone.';
        finishContactSyncProgress(progress, message, false);
        await themedAlert(message, { title: 'Duplicate contact needs review', kind: 'error' });
        return;
      }
      const currentEdits = localPhoneEdits(targetRows);
      const currentTotal = currentEdits.added.length + currentEdits.updated.length;
      if (!currentTotal) {
        const message = 'No Local contact changes remained to send to the iPhone.';
        finishContactSyncProgress(progress, message);
        toast('The Local workspace and iPhone already match for writable changes.');
        return;
      }
      const currentChanges = contactChangesFromEdits(currentEdits);
      await applyContactChangesIndividually(progress, currentChanges);
      setContactSyncProgressPhase(progress, 'Verifying the written contact fields on the iPhone…');
      await verifyContactWrites(currentChanges);
      markContactWritesVerified(progress, currentChanges);
      const message = `Successfully applied ${currentTotal} local contact change${currentTotal === 1 ? '' : 's'} to the iPhone.`;
      log($('ct-out'), message);
      finishContactSyncProgress(progress, message);
      toast(`Applied ${currentTotal} contact${currentTotal === 1 ? '' : 's'} to the iPhone.`);
      renderContactList();
      renderContactEditor();
      $('ct-subtitle').textContent = `${message} The phone read-back confirmed the writable fields.`;
    } catch (error) {
      finishContactSyncProgress(progress, String(error), false);
      throw error;
    }
  }, { label: 'Syncing contacts to iPhone', reportError: false });
}

function renderContactSync(editor) {
  const rows = contactSyncRows();
  const allReviewGroups = [
    ...contactDuplicateGroups(contactRecords, 'Local'),
    ...contactDuplicateGroups(phoneContactRecords, 'iPhone'),
  ];
  const duplicateGroups = allReviewGroups.filter((group) => group.confidence === 'high');
  const possibleGroups = allReviewGroups.filter((group) => group.confidence !== 'high');
  const counts = rows.reduce((summary, row) => {
    summary[row.state] = (summary[row.state] || 0) + 1;
    return summary;
  }, {});
  $('ct-title').textContent = 'Contact sync review';
  $('ct-subtitle').textContent = phoneContactsLoaded
    ? `${contactSyncModeLabel()} selected. Local and iPhone records are shown side by side; phone-side deletions are never automatic.`
    : 'Refresh the phone to build a comparison before applying any changes.';
  $('ct-new').disabled = true;
  $('ct-save').disabled = true;
  const summary = el('div', 'contact-sync-summary');
  [['local-only', 'Local only'], ['phone-only', 'Phone only'], ['changed', 'Changed'], ['duplicate', 'Confirmed duplicates'], ['possible', 'Review alerts'], ['matched', 'Matched']].forEach(([key, label]) => {
    const card = el('div', 'contact-sync-stat');
    const value = key === 'duplicate' ? duplicateGroups.length : key === 'possible' ? possibleGroups.length : counts[key] || 0;
    card.append(el('strong', null, String(value)), el('span', null, label));
    summary.append(card);
  });
  editor.append(summary);
  const appendReviewGroups = (groups, titleText, noteText) => {
    if (!groups.length) return;
    const review = el('section', 'contact-merge-review');
    const head = el('div', 'contact-merge-review-head');
    head.append(
      el('strong', null, `${groups.length} ${titleText}`),
      el('span', 'hint', noteText),
    );
    const list = el('div', 'contact-merge-review-list');
    groups.forEach((group) => {
      const item = el('div', 'contact-merge-review-item');
      const title = el('strong', null, `${group.side}: ${group.name}`);
      const confidence = group.confidence === 'high'
        ? 'High-confidence duplicate — review before syncing'
        : duplicateReviewReason(group);
      const evidence = el('span', 'hint', `${confidence} · ${group.members.length} records · ${group.signals.join(' · ')}`);
      const records = el('div', 'contact-merge-review-records');
      group.members.forEach(({ contact }) => {
        const record = el('div', 'contact-merge-review-record');
        record.append(el('span', 'badge', `${contactName(contact)} — ${contactDetail(contact)}`));
        if (group.side === 'iPhone' && group.confidence === 'high') {
          const remove = el('button', 'ghost contact-merge-review-delete', 'Delete this iPhone copy');
          remove.type = 'button';
          remove.title = `Delete ${contactName(contact)} from the iPhone`;
          remove.onclick = () => void busy(remove, () => deletePhoneContact(contact), {
            label: 'Deleting phone duplicate',
          });
          record.append(remove);
        }
        records.append(record);
      });
      const detail = el('div', 'contact-merge-review-detail');
      detail.append(records, el('p', 'contact-merge-review-explanation', duplicateReviewExplanation(group)));
      const actions = el('div', 'contact-merge-review-actions');
      if (group.side === 'Local' && group.confidence === 'high') {
        const merge = el('button', 'ghost', 'Merge Local copies');
        merge.type = 'button';
        merge.onclick = () => void mergeLocalDuplicateGroup(group, merge);
        actions.append(merge);
      } else if (group.side === 'iPhone' && group.confidence === 'high') {
        actions.append(el('span', 'hint', 'Choose exactly which iPhone copy to delete above.'));
      } else if (group.side === 'iPhone') {
        actions.append(el('span', 'hint', 'No deletion suggested. Remove a copy from Phone view only if you confirm it is wrong.'));
      } else {
        actions.append(el('span', 'hint', 'No automatic merge. Keep separate unless you confirm they are the same person.'));
      }
      item.append(title, evidence, detail, actions);
      list.append(item);
    });
    review.append(head, list);
    editor.append(review);
  };
  appendReviewGroups(duplicateGroups, `high-confidence duplicate group${duplicateGroups.length === 1 ? '' : 's'} need review`, 'These groups block write sync until you decide which records are genuine.');
  appendReviewGroups(possibleGroups, `review alert${possibleGroups.length === 1 ? '' : 's'}`, 'Informational only — different names sharing a number and same names with different details are not automatically merged or blocked.');
  const actions = el('div', 'row');
  const primaryLabel = contactSyncMode === 'two-way' ? 'Sync both ways'
    : contactSyncMode === 'local-to-phone' ? 'Sync Local → iPhone'
      : 'Sync iPhone → Local';
  const primary = el('button', 'act primary', primaryLabel);
  primary.type = 'button';
  const primaryHasChanges = contactSyncMode === 'two-way'
    ? counts['phone-only'] || counts['local-only'] || counts.changed
    : contactSyncMode === 'local-to-phone'
      ? counts['local-only'] || counts.changed
      : counts['phone-only'] || counts.changed;
  primary.disabled = !phoneContactsLoaded || !primaryHasChanges || duplicateGroups.length > 0;
  primary.title = duplicateGroups.length
    ? 'Resolve duplicate contact groups before syncing.'
    : `Run the configured ${contactSyncModeLabel()} contact sync.`;
  primary.onclick = () => {
    if (contactSyncMode === 'two-way') void syncContactsBothWays(primary, rows);
    else if (contactSyncMode === 'local-to-phone') void applyLocalChangesToPhone(primary, rows);
    else void applyPhoneChangesToLocal(primary, rows);
  };
  actions.append(primary, el('span', 'sync-count', `Configured mode: ${contactSyncModeLabel()}`));
  actions.append(el('span', 'hint', 'Change direction in Settings → Contacts. Phone-side deletions are not automatic.'));
  editor.append(actions);

  const table = document.createElement('table');
  table.className = 'contact-sync-table';
  const head = document.createElement('thead');
  head.innerHTML = '<tr><th>Contact</th><th>Status</th><th>Local</th><th>iPhone</th></tr>';
  table.append(head);
  const body = document.createElement('tbody');
  if (!rows.length) {
    const tr = document.createElement('tr');
    const td = el('td', 'hint', 'No local or phone contacts to compare.');
    td.colSpan = 4;
    tr.append(td);
    body.append(tr);
  }
  rows.forEach((row) => {
    const tr = document.createElement('tr');
    const name = row.local ? contactName(row.local) : contactName(row.phone);
    const localCell = el('td', 'contact-sync-side');
    localCell.append(contactSyncIndicator(row.state, 'local', row.local));
    const phoneCell = el('td', 'contact-sync-side');
    phoneCell.append(contactSyncIndicator(row.state, 'phone', row.phone));
    tr.append(
      el('td', null, name),
      el('td', 'sync-state', contactSyncStatusLabel(row.state)),
      localCell,
      phoneCell,
    );
    body.append(tr);
  });
  table.append(body);
  editor.append(table);
}

function isICloudContactSource(source = phoneContactSource) {
  return source?.source?.toLocaleLowerCase() === 'icloud';
}

function renderPhoneContactSourceNotice() {
  const notice = $('ct-device-source-notice');
  const importButton = $('ct-icloud-import');
  if (!notice || !importButton) return;
  const show = activeContactView === 'phone' && isICloudContactSource();
  notice.hidden = !show;
  importButton.hidden = !show;
  if (!show) return;
  notice.textContent = '';
  notice.append(
    el('strong', null, 'iCloud Contacts detected'),
    el('span', null, 'The iPhone is connected, but iOS does not expose this iCloud account through USB Contacts sync. Import an iCloud vCard into the local workspace, or turn off iCloud Contacts on the iPhone before trying cable sync.'),
  );
}

async function loadPhoneContactSource() {
  try {
    phoneContactSource = await core.invoke('contacts_device_source');
  } catch (_) {
    phoneContactSource = null;
  }
  renderPhoneContactSourceNotice();
  return phoneContactSource;
}

function setContactView(view) {
  activeContactView = view;
  document.querySelectorAll('.contact-view-tab').forEach((button) => {
    button.classList.toggle('active', button.dataset.contactView === view);
  });
  $('ct-new').hidden = view !== 'local';
  $('ct-new').disabled = view !== 'local';
  $('ct-source-import').hidden = view !== 'local';
  $('ct-import').hidden = view !== 'local';
  $('ct-save').hidden = true;
  $('ct-layout').classList.toggle('sync-view', view === 'sync');
  $('ct-refresh').hidden = view !== 'phone';
  $('ct-refresh').textContent = 'Refresh phone';
  if (view === 'phone' && !phoneContactSource) void loadPhoneContactSource();
  renderPhoneContactSourceNotice();
  renderContactList();
  renderContactEditor();
}

function sourceById(id) {
  return contactSources.find((source) => source.id === id) || null;
}

function contactSourceName(source) {
  if (!source) return 'address book';
  if (source.provider === 'thunderbird') return 'Thunderbird';
  if (source.provider === 'mailcraft') return 'Mailcraft';
  return source.label?.split(' — ')[0] || 'address book';
}

function contactSyncModeLabel(mode = contactSyncMode) {
  return mode === 'two-way'
    ? 'Two-way · keep both sides aligned'
    : mode === 'local-to-phone'
      ? 'Local → iPhone'
      : 'iPhone → Local';
}

function contactSyncIndicator(state, side, contact) {
  const present = Boolean(contact);
  let tone = present ? 'synced' : 'missing';
  let label = present ? 'Present' : 'Missing';
  let icon = present ? 'icon-check' : 'icon-x';
  if (state === 'matched') {
    tone = 'synced';
    label = 'Synced';
    icon = 'icon-check';
  } else if (state === 'changed' || state === 'duplicate') {
    tone = 'different';
    label = state === 'duplicate' ? 'Review' : 'Different';
    icon = 'icon-alert';
  }
  const sideLabel = side === 'phone' ? 'iPhone' : 'Local';
  const detail = contact ? contactDetail(contact) : 'not found';
  const title = `${sideLabel}: ${label} — ${detail}`;
  const indicator = el('span', `contact-sync-mark ${tone}`);
  indicator.title = title;
  indicator.setAttribute('aria-label', title);
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  svg.setAttribute('viewBox', '0 0 24 24');
  svg.setAttribute('aria-hidden', 'true');
  svg.innerHTML = {
    'icon-check': '<circle cx="12" cy="12" r="8.5"/><path d="m8 12 2.6 2.6L16.5 9"/>',
    'icon-x': '<circle cx="12" cy="12" r="8.5"/><path d="m9 9 6 6m0-6-6 6"/>',
    'icon-alert': '<path d="m12 4 8 15H4z"/><path d="M12 9v5M12 17.2h.01"/>',
  }[icon];
  indicator.append(svg, el('span', 'contact-sync-mark-label', label));
  return indicator;
}

function contactSyncStatusLabel(state) {
  return {
    matched: 'Synced',
    changed: 'Needs sync',
    duplicate: 'Review duplicate',
    'local-only': 'Local only',
    'phone-only': 'iPhone only',
  }[state] || state.replace('-', ' ');
}

async function loadContactSyncMode() {
  try {
    const mode = await core.invoke('get_contacts_sync_mode');
    contactSyncMode = ['phone-to-local', 'local-to-phone', 'two-way'].includes(mode)
      ? mode
      : 'two-way';
  } catch {
    contactSyncMode = 'two-way';
  }
  contactSyncModeLoaded = true;
  const select = $('st-contact-sync-mode');
  if (select) select.value = contactSyncMode;
  if (activeContactView === 'sync') renderContactEditor();
}

function renderContactSources() {
  const select = $('st-contact-source');
  select.textContent = '';
  if (!contactSources.length) {
    select.append(el('option', null, 'No supported address book detected'));
    select.value = '';
  } else {
    contactSources.forEach((source) => {
      const option = el('option', null, source.label);
      option.value = source.id;
      select.append(option);
    });
    if (selectedContactSource && sourceById(selectedContactSource.id)) select.value = selectedContactSource.id;
    else selectedContactSource = contactSources[0];
  }
  select.value = selectedContactSource?.id || '';
  const source = selectedContactSource;
  $('st-contact-source-detail').textContent = source
    ? `${source.detail}${source.path ? ` · ${source.path}` : ''}`
    : 'No source selected. You can always import a vCard, CSV, or LDIF file manually.';
  $('st-contact-use').disabled = !source;
  $('ct-source-import').disabled = !source?.importable || !contactsDir;
  $('ct-source-import').textContent = source
    ? `Refresh from ${contactSourceName(source)}`
    : 'Refresh address book';
  $('ct-source-import').title = source?.importable
    ? `Refresh Local contacts from ${source.label}`
    : source?.detail || 'Select a supported address book in Settings first.';
  $('ct-source-summary').textContent = source ? source.label : 'No desktop address book selected';
}

async function loadContactSources() {
  try {
    contactSources = await core.invoke('contacts_detect_sources');
    selectedContactSource = await core.invoke('contacts_get_source');
    if (selectedContactSource && !contactSources.some((source) => source.id === selectedContactSource.id)) {
      contactSources.unshift({
        ...selectedContactSource,
        importable: false,
        detail: 'Saved source is not currently detected. Detect it again or choose another source.',
      });
    }
    contactSourcesLoaded = true;
    renderContactSources();
  } catch (error) {
    contactSources = [];
    selectedContactSource = null;
    $('st-contact-source-detail').textContent = `Could not detect address books: ${error}`;
    renderContactSources();
  }
}

async function useSelectedContactSource() {
  const source = selectedContactSource;
  if (!source) return;
  await core.invoke('contacts_set_source', { source });
  renderContactSources();
  toast(`${source.label} selected as the desktop address book.`);
}

async function loadLocalContacts() {
  if (!contactsDir) {
    contactsLoaded = false;
    contactRecords = [];
    dirtyContactIds = new Set();
    contactsDirty = false;
    selectedContactId = null;
    renderContactList();
    renderContactEditor();
    $('ct-subtitle').textContent = 'Choose a Contacts folder in Settings first.';
    renderContactSources();
    return;
  }
  contactRecords = await core.invoke('contacts_local_list', { dir: contactsDir });
  // A selected desktop address book is the Local source of truth when the
  // workspace has not been initialized yet. Do this once so opening Local
  // behaves like the Music and Photos source tabs, without duplicating an
  // already-managed local workspace on every refresh.
  if (!contactRecords.length && selectedContactSource?.importable && !localSourceAutoImportAttempted) {
    localSourceAutoImportAttempted = true;
    try {
      await core.invoke('contacts_import_source', { dir: contactsDir, source: selectedContactSource });
      contactRecords = await core.invoke('contacts_local_list', { dir: contactsDir });
      if (contactRecords.length) toast(`${selectedContactSource.label} loaded into the local workspace.`);
    } catch (error) {
      $('ct-subtitle').textContent = `Could not load ${selectedContactSource.label}: ${error}`;
    }
  }
  contactsLoaded = true;
  if (!contactRecords.some((contact) => contact.id === selectedContactId)) selectedContactId = contactRecords[0]?.id ?? null;
  dirtyContactIds = new Set();
  contactsDirty = false;
  $('ct-save').disabled = !contactRecords.length;
  $('ct-subtitle').textContent = contactRecords.length
    ? 'Local working copy. Refresh from iPhone to pull a new snapshot.'
    : 'Refresh from iPhone or import a vCard/CSV file to begin.';
  renderContactList();
  renderContactEditor();
  renderContactSources();
}

async function refreshContactsFromPhone() {
  if (!contactsDir) { await themedAlert('Choose a Contacts folder in Settings first.', { title: 'Contacts folder required' }); return; }
  if (contactsDirty && !await themedConfirm('Discard unsaved local contact changes and refresh from the iPhone?', {
    title: 'Discard unsaved changes', confirmLabel: 'Discard changes', kind: 'error',
  })) return;
  await busy($('ct-refresh'), async () => {
    $('ct-subtitle').textContent = 'Keep the iPhone unlocked and connected. If iOS asks, enter the device passcode on the iPhone itself.';
    await loadPhoneContactSource();
    phoneContactRecords = await core.invoke('contacts_list', { dir: contactsDir });
    phoneContactsLoaded = true;
    if (!contactRecords.length && phoneContactRecords.length) {
      contactRecords = JSON.parse(JSON.stringify(phoneContactRecords));
      dirtyContactIds = new Set(contactRecords.map((contact) => String(contact.id)));
      contactsDirty = dirtyContactIds.size > 0;
      $('ct-subtitle').textContent = `${phoneContactRecords.length} contacts loaded. A local working copy was initialized; save it when ready.`;
    } else {
    $('ct-subtitle').textContent = phoneContactRecords.length
      ? `${phoneContactRecords.length} contacts loaded from the iPhone. Review them in Sync before merging.`
      : isICloudContactSource()
        ? 'The iPhone reported iCloud Contacts, which are not available through USB sync. Use Import iCloud vCard to bring them into the local workspace.'
        : 'The iPhone returned no contacts over live cable sync. Check the Contacts account on the iPhone, then try again.';
    }
    contactsLoaded = true;
    selectedContactId = (activeContactView === 'phone' ? phoneContactRecords : contactRecords)[0]?.id ?? null;
    renderContactList();
    renderContactEditor();
    log($('ct-out'), `Loaded ${phoneContactRecords.length} contact(s) from the iPhone.`);
    toast(phoneContactRecords.length
      ? 'Contacts loaded from the iPhone.'
      : isICloudContactSource()
        ? 'iCloud Contacts detected; USB contacts were not loaded.'
        : 'No contacts were returned by the iPhone.');
  }, { label: 'Reading contacts' });
}

async function refreshContactsWhenAvailable() {
  if (!devicePresent || !contactsDir || phoneContactsLoaded || contactsDirty || contactsAutoRefreshInFlight) return;
  contactsAutoRefreshInFlight = true;
  try {
    await refreshContactsFromPhone();
  } finally {
    contactsAutoRefreshInFlight = false;
  }
}

$('ct-search').oninput = (event) => {
  contactSearch = event.currentTarget.value;
  renderContactList();
};

document.querySelectorAll('.contact-view-tab').forEach((button) => {
  button.onclick = () => setContactView(button.dataset.contactView);
});

$('ct-new').onclick = () => {
  const id = contactRecords.reduce((max, contact) => Math.max(max, Number(contact.id) || 0), 0) + 1;
  const contact = blankContact();
  contact.id = id;
  contactRecords.unshift(contact);
  selectedContactId = id;
  markContactsDirty();
  renderContactEditor();
};

async function saveLocalContact(contact) {
  if (activeContactView !== 'local' || !contact) return;
  if (!contactsDir) { await themedAlert('Choose a Contacts folder in Settings first.', { title: 'Contacts folder required' }); return; }
  await core.invoke('contacts_save_one', { dir: contactsDir, contact });
  dirtyContactIds.delete(String(contact.id));
  contactsDirty = dirtyContactIds.size > 0;
  $('ct-subtitle').textContent = contactsDirty
    ? 'Contact saved. Other local changes are still unsaved.'
    : 'Saved local working copy. Export it for Thunderbird, Mailcraft, or another address book.';
  renderContactList();
  renderContactEditor();
  log($('ct-out'), `Saved ${contactName(contact)} locally.`);
  toast(`${contactName(contact)} saved locally.`);
}

async function deletePhoneContact(contact) {
  if (!contact || !phoneContactsLoaded) {
    await themedAlert('Refresh the iPhone contacts first, then choose the contact to delete.', {
      title: 'iPhone contacts required',
    });
    return;
  }
  const id = Number(contact.id);
  if (!Number.isInteger(id) || id <= 0) {
    await themedAlert('This phone contact does not have a valid device identifier, so it cannot be deleted safely.', {
      title: 'Phone contact cannot be deleted', kind: 'error',
    });
    return;
  }
  const name = contactName(contact);
  if (!await themedConfirm(
    `Delete ${name} from the iPhone? This removes the iPhone contact and its phone, email, address, and URL records. The Local workspace will not be changed.`,
    { title: 'Delete contact from iPhone', confirmLabel: 'Delete from iPhone', kind: 'error' },
  )) return;

  const progress = openContactSyncProgress('Deleting contact from iPhone', [{
    name,
    direction: 'iPhone',
  }]);
  try {
    const current = phoneContactRecords.find((candidate) => Number(candidate.id) === id);
    if (!current) {
      const message = `${name} is no longer present in the current iPhone snapshot.`;
      finishContactSyncProgress(progress, message, false);
      await themedAlert(message, { title: 'Contact already removed' });
      return;
    }
    startContactSyncProgressEntry(progress, 0, `Removing ${name} and its detail records…`);
    setContactSyncProgressPhase(progress, 'Writing the deletion to the iPhone…');
    progress.current.textContent = 'The iPhone is processing the contact deletion…';
    await applyContactEdits({ added: [], updated: [], deleted: [id] });
    completeContactSyncProgressEntry(progress, 0);
    phoneContactRecords = phoneContactRecords.filter((candidate) => Number(candidate.id) !== id);
    if (Number(selectedContactId) === id) {
      selectedContactId = phoneContactRecords[0]?.id ?? null;
    }
    const message = `Successfully deleted ${name} from the iPhone.`;
    $('ct-subtitle').textContent = 'The contact was deleted. The Phone view is being refreshed; Local contacts were not changed.';
    log($('ct-out'), message);
    finishContactSyncProgress(progress, `${message} The Phone view was updated; final refresh is pending.`);
    toast(message);
    renderContactList();
    renderContactEditor();
    $('ct-subtitle').textContent = `${message} Refresh Phone to verify the device snapshot.`;
  } catch (error) {
    finishContactSyncProgress(progress, String(error), false);
    throw error;
  }
}

async function deleteLocalContact(contact) {
  if (activeContactView !== 'local' || !contact) return;
  if (!contactsDir) { await themedAlert('Choose a Contacts folder in Settings first.', { title: 'Contacts folder required' }); return; }
  if (!contact) return;
  const name = contactName(contact);
  const pending = contactsDirty ? ' Other unsaved local changes will remain unsaved.' : '';
  if (!await themedConfirm(`Delete ${name} from the iPhoneMagic local workspace immediately? This will not change Thunderbird or the iPhone.${pending}`, {
    title: 'Delete local contact', confirmLabel: 'Delete', kind: 'error',
  })) return;
  const previousRecords = contactRecords;
  const previousSelectedId = selectedContactId;
  const previousDirty = contactsDirty;
  const previousDirtyIds = new Set(dirtyContactIds);
  contactRecords = contactRecords.filter((candidate) => candidate !== contact);
  dirtyContactIds.delete(String(contact.id));
  contactsDirty = dirtyContactIds.size > 0;
  selectedContactId = contactRecords[0]?.id ?? null;
  try {
    await core.invoke('contacts_delete_one', { dir: contactsDir, id: Number(contact.id) });
  } catch (error) {
    contactRecords = previousRecords;
    selectedContactId = previousSelectedId;
    contactsDirty = previousDirty;
    dirtyContactIds = previousDirtyIds;
    renderContactList();
    renderContactEditor();
    throw error;
  }
  $('ct-subtitle').textContent = contactsDirty
    ? 'Contact deleted locally and saved. Other local changes are still unsaved.'
    : 'Contact deleted locally and saved. Thunderbird and the iPhone were not changed.';
  renderContactList();
  renderContactEditor();
  toast('Contact deleted from the local workspace.');
}

$('ct-delete').onclick = () => {
  void busy($('ct-delete'), () => deleteLocalContact(currentContact()), { label: 'Deleting contact' });
};

$('ct-refresh').onclick = refreshContactsFromPhone;

async function importContactFile(toastMessage = 'Contacts imported into the local workspace.') {
  if (!contactsDir) { await themedAlert('Choose a Contacts folder in Settings first.', { title: 'Contacts folder required' }); return; }
  const file = await core.invoke('pick_contact_file');
  if (!file) return;
  await core.invoke('contacts_import', { dir: contactsDir, file });
  await loadLocalContacts();
  setContactView('local');
  log($('ct-out'), `Imported contacts from ${file}.`);
  toast(toastMessage);
}

$('ct-icloud-import').onclick = () => busy(
  $('ct-icloud-import'),
  () => importContactFile('iCloud vCard imported into the local workspace.'),
  { label: 'Importing iCloud contacts' },
);

$('ct-source-import').onclick = () => busy($('ct-source-import'), async () => {
  if (!contactsDir) { await themedAlert('Choose a Contacts folder in Settings first.', { title: 'Contacts folder required' }); return; }
  if (!selectedContactSource?.importable) { await themedAlert('Select an importable address book source in Settings first.', { title: 'Address book source required' }); return; }
  if (contactsDirty && !await themedConfirm(`Refresh Local contacts from ${contactSourceName(selectedContactSource)} and discard unsaved local changes?`, {
    title: 'Discard unsaved changes', confirmLabel: 'Refresh contacts', kind: 'error',
  })) return;
  await core.invoke('contacts_import_source', { dir: contactsDir, source: selectedContactSource });
  await loadLocalContacts();
  setContactView('local');
  toast(`Local contacts refreshed from ${contactSourceName(selectedContactSource)}.`);
});

$('ct-import').onclick = () => busy($('ct-import'), async () => {
  await importContactFile();
});

$('ct-save').onclick = () => busy($('ct-save'), async () => {
  if (!contactsDir) { await themedAlert('Choose a Contacts folder in Settings first.', { title: 'Contacts folder required' }); return; }
  await core.invoke('contacts_save', { dir: contactsDir, contacts: contactRecords });
  dirtyContactIds.clear();
  contactsDirty = false;
  $('ct-save').disabled = !contactRecords.length;
  $('ct-subtitle').textContent = 'Saved local working copy. Export it for Thunderbird, Mailcraft, or another address book.';
  log($('ct-out'), `Saved ${contactRecords.length} contact(s) locally.`);
  toast('Local contact changes saved.');
});

$('ct-export').onclick = () => busy($('ct-export'), async () => {
  if (!contactsDir) { await themedAlert('Choose a Contacts folder in Settings first.', { title: 'Contacts folder required' }); return; }
  if (contactsDirty) {
    await core.invoke('contacts_save', { dir: contactsDir, contacts: contactRecords });
    dirtyContactIds.clear();
    contactsDirty = false;
  }
  const format = $('ct-export-format').value;
  const out = await core.invoke('contacts_export', { dir: contactsDir, format });
  log($('ct-out'), out);
  toast('Contact export completed.');
});

$('st-contact-source').onchange = (event) => {
  selectedContactSource = sourceById(event.currentTarget.value);
  renderContactSources();
};

$('st-contact-detect').onclick = () => busy($('st-contact-detect'), loadContactSources, { label: 'Detecting address books' });
$('st-contact-use').onclick = () => busy($('st-contact-use'), useSelectedContactSource, { label: 'Saving address book source' });
$('st-contact-sync-mode').onchange = async (event) => {
  const select = event.currentTarget;
  const mode = ['phone-to-local', 'local-to-phone', 'two-way'].includes(select.value)
    ? select.value
    : 'two-way';
  select.disabled = true;
  try {
    await core.invoke('set_contacts_sync_mode', { mode });
    contactSyncMode = mode;
    contactSyncModeLoaded = true;
    if (activeContactView === 'sync') renderContactEditor();
    toast(`Contact sync mode set to ${contactSyncModeLabel(mode)}.`);
  } catch (error) {
    select.value = contactSyncMode;
    toast(`Could not save contact sync mode: ${String(error)}`, 'err');
  } finally {
    select.disabled = false;
  }
};

window.addEventListener('contacts-page-opened', () => {
  void (async () => {
    if (!contactSyncModeLoaded) await loadContactSyncMode();
    if (!contactSourcesLoaded) await loadContactSources();
    if (!contactsLoaded) await loadLocalContacts();
    await loadPhoneContactSource();
    await refreshContactsWhenAvailable();
  })();
});
window.addEventListener('device-connected', () => {
  if (document.querySelector('#page-contacts.active')) void refreshContactsWhenAvailable();
});
window.addEventListener('contacts-settings-opened', () => {
  if (!contactSyncModeLoaded) void loadContactSyncMode();
  if (!contactSourcesLoaded) void loadContactSources();
});
window.addEventListener('contacts-folder-changed', () => {
  contactsLoaded = false;
  phoneContactsLoaded = false;
  phoneContactRecords = [];
  localSourceAutoImportAttempted = false;
  renderContactSources();
  void (async () => {
    if (!contactSourcesLoaded) await loadContactSources();
    await loadLocalContacts();
  })();
});

void loadContactSyncMode();
