/**
 * Device-local persistence for Markdown heading fold state per note.
 * Stored in `localStorage` so folding never mutates `NoteItem.updatedAt` or triggers WebDAV sync.
 */

export const NOTE_FOLDS_STORAGE_KEY = 'desktag_note_folds_v1';

type NoteFoldMap = Record<string, string[]>;

let memoryCache: NoteFoldMap | null = null;

function arraysEqual(a: readonly string[], b: readonly string[]): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}

function readStoreFromStorage(): NoteFoldMap {
  if (typeof window === 'undefined') return {};
  try {
    const raw = window.localStorage.getItem(NOTE_FOLDS_STORAGE_KEY);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      return {};
    }
    const clean: NoteFoldMap = {};
    for (const [noteId, val] of Object.entries(parsed as Record<string, unknown>)) {
      if (Array.isArray(val)) {
        clean[noteId] = val.filter((item): item is string => typeof item === 'string');
      }
    }
    return clean;
  } catch {
    return {};
  }
}

function getStore(fresh = false): NoteFoldMap {
  if (fresh || memoryCache === null) {
    memoryCache = readStoreFromStorage();
  }
  return memoryCache;
}

function writeStoreToStorage(store: NoteFoldMap): void {
  if (typeof window === 'undefined') return;
  try {
    window.localStorage.setItem(NOTE_FOLDS_STORAGE_KEY, JSON.stringify(store));
  } catch {
    // Ignore storage quota / privacy-mode errors
  }
}

/**
 * Returns the saved collapsed heading keys for `noteId`, or `null` if no local record exists yet.
 * Distinguishes `null` (unseen on this device -> default all collapsed) from `[]` (explicitly all expanded).
 */
export function loadNoteFoldKeys(
  noteId: string,
  options?: { fresh?: boolean },
): string[] | null {
  if (!noteId) return null;
  const store = getStore(options?.fresh === true);
  return Object.prototype.hasOwnProperty.call(store, noteId)
    ? store[noteId]
    : null;
}

/**
 * Saves collapsed heading keys for `noteId` locally.
 * No-ops when the persisted array is already identical to avoid I/O while typing.
 */
export function saveNoteFoldKeys(noteId: string, keys: readonly string[]): void {
  if (!noteId) return;
  const store = getStore();
  const prev = Object.prototype.hasOwnProperty.call(store, noteId)
    ? store[noteId]
    : undefined;
  if (prev !== undefined && arraysEqual(prev, keys)) {
    return;
  }
  store[noteId] = keys.slice();
  writeStoreToStorage(store);
}

/**
 * Removes persisted fold state for a deleted note.
 */
export function removeNoteFoldKeys(noteId: string): void {
  if (!noteId) return;
  const store = getStore();
  if (!Object.prototype.hasOwnProperty.call(store, noteId)) return;
  delete store[noteId];
  writeStoreToStorage(store);
}

/**
 * Subscribes to cross-window `localStorage` updates for `noteId` (e.g. main panel <-> standalone note window).
 */
export function subscribeNoteFoldChanges(
  noteId: string,
  onChange: (keys: string[] | null) => void,
): () => void {
  if (typeof window === 'undefined' || !noteId) return () => {};
  const handleStorage = (e: StorageEvent) => {
    if (e.key !== null && e.key !== NOTE_FOLDS_STORAGE_KEY) return;
    memoryCache = null;
    onChange(loadNoteFoldKeys(noteId, { fresh: true }));
  };
  window.addEventListener('storage', handleStorage);
  return () => window.removeEventListener('storage', handleStorage);
}
