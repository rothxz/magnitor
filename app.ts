// Magnitor: the quick sources. The Rust crate in data/ answers `usage` and `contents`, walking the
// folders on many threads; this answers the disk's size with `df`, the apps' names from
// Spotlight, Show in Finder and a local server's page with `open`, moves Developer Files and
// Storage's items to the Trash (modules/apple's `trash`, Finder's own, so Put Back works) and deletes for good what it
// moved there when asked (`purge`), resolves a folder Settings' picker chose, and keeps the desktop
// widget: the blocks the person chose in Settings (`widgetBlocks` and its edits), the machine's
// reading (`saveWidget`), and the widget's own refresh (`widgetBoard`), which reads both and asks
// GitHub and the JSON blocks' URLs itself, so those rows update while Magnitor is closed. Every
// child runs with the home directory as its working directory, so paths here are relative to it.
import type { Result, Storage, TypeScriptAnswer, TypeScriptSources } from './app.contract.d.ts';
import { execFile } from '@exact/child-process';

// The widget's last reading, written by the app and read by the widget's refresh.
const WIDGET_FILE = 'app:/data/widget.json';
// The widget's blocks, in Settings' order, written by Settings and read by the widget's refresh.
const BLOCKS_FILE = 'app:/data/widget-blocks.json';
// The GitHub token Settings keeps. The app reads it; the widget does only once app.json's widget sets
// `requiresSecrets` (shared Keychain profiles), else private repositories update while Magnitor runs.
const GITHUB_TOKEN = 'github-token';

export const grants = [
  'process.spawn /bin/df',
  'process.spawn /usr/bin/mdfind',
  'process.spawn /usr/bin/mdls',
  'process.spawn /usr/bin/open',
  'fs.read app:/data/widget.json',
  'fs.write app:/data/widget.json',
  'fs.read app:/data/widget-blocks.json',
  'fs.write app:/data/widget-blocks.json',
  // The widget's rows: GitHub's API (api.github.com) and any HTTPS address a JSON block names.
  'net.fetch https:',
  'secret.keep github-token',
  // A folder Settings' picker chose, as its path on disk (`folderPath`).
  'fs.read doc:/',
  'device.notifications purpose.notifications',
  'device.global-shortcuts',
  // Sharing with Magnitor Remote: the Rust crate announces this Mac by Bonjour (data/src/share.rs).
  'device.local-network purpose.localNetwork',
  'net.dns-sd _magnitor._tcp',
].join('\n');

// Finder's decimal units: 511 KB, 211.2 MB, 2 GB (data/src/lib.rs's `format_bytes`).
export function formatBytes(bytes: number): string {
  if (bytes < 1000) return `${bytes} bytes`;
  if (bytes < 1e6) return `${Math.round(bytes / 1e3)} KB`;
  const [n, unit] = bytes < 1e9 ? [bytes / 1e6, 'MB'] : bytes < 1e12 ? [bytes / 1e9, 'GB'] : [bytes / 1e12, 'TB'];
  return `${(Math.round(n * 10) / 10).toFixed(1).replace(/\.0$/, '')} ${unit}`;
}

// What Developer Files may move to the Trash, kept in step with data/src/devclean.rs: a
// project folder by its name (RULES), or a tool's cache by its path from home (CACHES). The view
// sends only what the scan found; this refuses anything else, whatever asks.
const PROJECT_FOLDERS = new Set([
  'node_modules', '.next', '.nuxt', '.svelte-kit', '.turbo', '.parcel-cache', '.angular', 'target', '.build', 'Pods',
  'build', '.gradle', '.dart_tool', '.venv', 'venv', '.zig-cache', '_build', 'deps', '.stack-work', 'dist-newstyle',
]);
// RULES' `cmake-build-*`: CLion's build folders, by their start.
const PROJECT_FOLDER_STARTS = ['cmake-build-'];

function projectFolder(name: string): boolean {
  return PROJECT_FOLDERS.has(name) || PROJECT_FOLDER_STARTS.some((s) => name.startsWith(s) && name.length > s.length);
}
const CACHES = new Set([
  'Library/Developer/Xcode/DerivedData', 'Library/Caches/com.apple.dt.Xcode', 'Library/Developer/CoreSimulator/Caches',
  'Library/Developer/Xcode/iOS DeviceSupport', 'Library/Developer/Xcode/watchOS DeviceSupport',
  'Library/Developer/Xcode/tvOS DeviceSupport', 'Library/Developer/Xcode/visionOS DeviceSupport',
  'Library/Developer/Xcode/Archives', '.npm/_cacache', 'Library/Caches/Yarn', 'Library/pnpm/store', '.bun/install/cache',
  'Library/Caches/Homebrew', 'Library/Caches/CocoaPods', '.gradle/caches', '.m2/repository', '.cargo/registry',
  'Library/Caches/pip', 'Library/Caches/go-build', 'Library/Caches/node-gyp', 'Library/Caches/typescript',
  'Library/Caches/deno', 'Library/Caches/JetBrains', 'Library/Caches/ms-playwright', 'Library/Caches/Cypress',
  '.cache/puppeteer',
]);

// A path from home that Developer Files may move: a known cache, or a project folder inside a
// project the scan walks (not under Library or a hidden folder, as devclean.rs's walk skips).
// An absolute path is a project folder inside one of the folders Settings adds to the walk.
export function trashable(path: string, roots: string[] = []): boolean {
  if (path.startsWith('/')) {
    const root = roots.find((r) => r.startsWith('/') && r.length > 1 && path.startsWith(r.endsWith('/') ? r : `${r}/`));
    if (!root) return false;
    const inner = path.slice(root.length).replace(/^\//, '');
    const parts = inner.split('/');
    return parts.length >= 2 && !parts.some((p) => p === '' || p === '.' || p === '..') && projectFolder(parts[parts.length - 1]);
  }
  const parts = path.split('/');
  if (path === '' || parts.some((p) => p === '' || p === '.' || p === '..')) return false;
  if (CACHES.has(path)) return true;
  return parts.length >= 2 && parts[0] !== 'Library' && !parts[0].startsWith('.') && projectFolder(parts[parts.length - 1]);
}

// The folders Storage measures, from home (data/src/lib.rs's FOLDERS). What is directly in one
// may go to the Trash from its contents, one item at a time and asked first: never the folder
// itself, nor anything deeper the view never listed.
const MEASURED = [
  'Library/Caches', 'Library/Developer/Xcode/DerivedData', 'Documents', 'Downloads', 'Desktop', 'Pictures', 'Movies', 'Music',
];

export function storageItem(path: string): boolean {
  const folder = MEASURED.find((m) => path.startsWith(`${m}/`));
  if (!folder) return false;
  const name = path.slice(folder.length + 1);
  return name !== '' && name !== '.' && name !== '..' && !name.includes('/');
}

const items = (n: number) => `${n} ${n === 1 ? 'item' : 'items'}`;

// What the Trash took, as the view's notice says it.
export function trashMessage(asked: number, moved: number, bytes: number): string {
  if (moved === 0) return asked === 1 ? 'Couldn’t move it to the Trash. It may be in use or protected.' : 'Couldn’t move them to the Trash. They may be in use or protected.';
  if (moved < asked) return `Moved ${moved} of ${items(asked)} to the Trash. The rest are in use or protected.`;
  return `Moved ${items(moved)} to the Trash. Delete ${moved === 1 ? 'it' : 'them'} from the Trash to free ${formatBytes(bytes)}.`;
}

// What deleting the moved items did, as the view's notice says it.
export function purgeMessage(asked: number, deleted: number, bytes: number, denied: boolean): string {
  if (deleted === 0) {
    return denied
      ? 'macOS didn’t let Magnitor into the Trash. Empty it in Finder, or give Magnitor Full Disk Access in System Settings › Privacy & Security.'
      : 'Nothing was deleted: the items are no longer in the Trash.';
  }
  if (deleted < asked) return `Deleted ${deleted} of ${items(asked)}. The rest are no longer in the Trash.`;
  return `Deleted ${items(deleted)} for good, freeing ${formatBytes(bytes)}.`;
}

// A local server's page: Ports opens nothing else.
export function localUrl(url: string): boolean {
  return /^http:\/\/localhost:\d{1,5}$/.test(url);
}

// A program that ran and exited with a status answers its output; not starting, a signal
// or the timeout throws.
async function run(program: string, args: string[]): Promise<string> {
  try {
    return (await execFile(program, args, { encoding: 'utf8', timeout: 60_000, maxBuffer: 4 << 20 })).stdout;
  } catch (e) {
    const { code, stdout, killed } = e as { code?: unknown; stdout?: unknown; killed?: boolean };
    if (typeof code === 'number' && !killed && typeof stdout === 'string') return stdout;
    throw e;
  }
}

// `df -k .`: the second line's fields are filesystem, size, used, available (KiB).
export function parseDf(out: string): { size: number; free: number } {
  const fields = (out.trim().split('\n')[1] ?? '').trim().split(/\s+/);
  return { size: Number(fields[1] ?? 0) * 1024, free: Number(fields[3] ?? 0) * 1024 };
}

// Each installed app's name by its bundle id, lowercased, asked of Spotlight once and kept.
// With no answer from Spotlight the folders keep their own names.
let installed: Promise<Map<string, string>> | undefined;
async function installedApps(): Promise<Map<string, string>> {
  const names = new Map<string, string>();
  try {
    const apps = (await run('/usr/bin/mdfind', ["kMDItemContentType == 'com.apple.application-bundle'"])).split('\n').filter((p) => p.endsWith('.app'));
    if (apps.length === 0) return names;
    // `-raw` prints each app's two values in the order named, NUL after each but the last.
    const fields = (await run('/usr/bin/mdls', ['-name', 'kMDItemCFBundleIdentifier', '-name', 'kMDItemDisplayName', '-raw', ...apps])).split('\0');
    for (let i = 0; i + 1 < fields.length; i += 2) {
      const id = fields[i].trim().toLowerCase(), name = fields[i + 1].trim().replace(/\.app$/, '');
      if (id && id !== '(null)' && name && name !== '(null)' && !names.has(id)) names.set(id, name);
    }
  } catch {
    // Spotlight off or refused: folder names stand.
  }
  return names;
}

// The sources Rust does not answer (data/src/lib.rs's RUST_SOURCES).
const sources: TypeScriptSources = {
  disk: async ([_generation, _minute]): Promise<Result<'disk'>> => {
    try {
      const { size, free } = parseDf(await run('/bin/df', ['-k', '.']));
      return { size, free: formatBytes(free), freeBytes: free };
    } catch {
      return { size: 0, free: '', freeBytes: 0 };
    }
  },
  // The name of the app that keeps each cache folder, in the folders' order ("" for none):
  // many are named by the bundle id of their app (`com.apple.Safari`).
  appNamesFor: async ([folders]): Promise<Result<'appNamesFor'>> => {
    const names = await (installed ??= installedApps());
    return folders.map((folder) => ({ id: folder, name: names.get(folder.toLowerCase()) ?? '' }));
  },
  // Finder, with the item selected in its folder.
  reveal: async ([path]): Promise<Result<'reveal'>> => {
    try {
      await execFile('/usr/bin/open', ['-R', path], { encoding: 'utf8', timeout: 10_000 });
      return { ok: true };
    } catch {
      return { ok: false };
    }
  },
  // A server's page in the browser, from Ports.
  openUrl: async ([url]): Promise<Result<'openUrl'>> => {
    if (!localUrl(url)) return { ok: false };
    try {
      await execFile('/usr/bin/open', [url], { encoding: 'utf8', timeout: 10_000 });
      return { ok: true };
    } catch {
      return { ok: false };
    }
  },
  // Developer Files, or an item in one of Storage's folders, to the Trash, by the native module
  // (FileManager's `trashItem`, as Finder moves them). `bytes` is what the view chose, for the
  // notice.
  trashItems: async ([paths, bytes, roots], _store, _storage, native): Promise<Result<'trashItems'>> => {
    const asked = paths.filter((p) => trashable(p, roots) || storageItem(p));
    if (asked.length === 0) return { ok: false, moved: [], message: 'Nothing here can be moved to the Trash.' };
    if (!native?.available) return { ok: false, moved: [], message: 'The Mac app moves files to the Trash.' };
    try {
      const reply = (await native.later({ op: 'trash', paths: asked })) as { moved?: unknown };
      const moved = Array.isArray(reply.moved) ? asked.filter((p) => (reply.moved as unknown[]).includes(p)) : [];
      // Refused paths count as not moved.
      return { ok: moved.length > 0, moved, message: trashMessage(paths.length, moved.length, bytes) };
    } catch (e) {
      return { ok: false, moved: [], message: `Couldn’t move to the Trash: ${(e as Error).message}` };
    }
  },
  // What Developer Files moved to the Trash this session, deleted for good: the native module
  // removes only the items its own moves put there, nothing else in the Trash.
  purgeTrashed: async ([paths, bytes], _store, _storage, native): Promise<Result<'purgeTrashed'>> => {
    if (!native?.available) return { ok: false, moved: [], message: 'The Mac app empties what it moved.' };
    try {
      const reply = (await native.later({ op: 'purge', paths })) as { deleted?: unknown; denied?: unknown };
      const deleted = Array.isArray(reply.deleted) ? paths.filter((p) => (reply.deleted as unknown[]).includes(p)) : [];
      return { ok: deleted.length > 0, moved: deleted, message: purgeMessage(paths.length, deleted.length, bytes, reply.denied === true) };
    } catch (e) {
      return { ok: false, moved: [], message: `Couldn’t delete them: ${(e as Error).message}` };
    }
  },
  // A folder Settings' picker chose (`doc:/1/Work`), as the walk reads it: its path on disk.
  folderPath: async ([doc], _store, storage): Promise<Result<'folderPath'>> => {
    try {
      return { path: await storage.fs.realpath(doc) };
    } catch {
      return { path: '' };
    }
  },
  // The machine's reading for the widget, kept until the next, with the GitHub and JSON blocks'
  // answers, asked here without the refresh's deadline: GitHub can take over a second, more
  // than the widget's refresh has. Each write reloads the widget's timeline, which shows these
  // answers while they are fresh and asks again itself only once they are not (Magnitor closed).
  // Without a token GitHub answers 60 requests an hour, so then GitHub's are asked a minute
  // apart for each GitHub row and one more; a failed answer keeps the last good one.
  saveWidget: async ([cpu, memory, pressure, free, freeShare, at], store, storage): Promise<Result<'saveWidget'>> => {
    try {
      const [blocks, last] = await Promise.all([loadBlocks(storage), readReading(storage)]);
      const network = blocks.filter(isNetwork), token = tokenOf(store);
      const github = network.filter((b) => b.kind === 'github').length;
      const every = github > 0 && token === '' ? (github + 1) * 60_000 : 60_000;
      let net = network.length > 0 ? last?.net ?? null : null;
      const missing = network.some((b) => !net?.items[blockKey(b)]);
      if (network.length > 0 && (!net || missing || at < net.at || at - net.at >= every - 5_000)) {
        const signal = AbortSignal.timeout(APP_FETCH_MS);
        const asked = await Promise.all(network.map((b) => networkItem(b, at, token, fetch as unknown as Fetch, signal)));
        const items: Record<string, WidgetItem> = {};
        network.forEach((b, i) => {
          const kept = net?.items[blockKey(b)];
          items[blockKey(b)] = asked[i].ok || !kept ? asked[i].item : kept;
        });
        net = { at, every, items };
      }
      const reading: WidgetReading = { cpu, memory, pressure, free, freeShare, at, net };
      await storage.fs.atomicWriteFile(WIDGET_FILE, encode(reading));
      return { ok: true };
    } catch {
      return { ok: false };
    }
  },
  // The widget's blocks, in order: those Settings saved, none before it saves any.
  widgetBlocks: (_args, _store, storage): Promise<Result<'widgetBlocks'>> => loadBlocks(storage),
  addWidgetBlock: async ([kind, label, repo, workflow, branch, url, path, suffix, max], _store, storage): Promise<Result<'addWidgetBlock'>> => {
    try {
      const blocks = await loadBlocks(storage);
      const id = blocks.reduce((m, b) => Math.max(m, b.id), 0) + 1;
      const block = widgetBlock({ id, kind, label, repo, workflow, branch, url, path, suffix, max });
      if (!block || blocks.length >= MAX_BLOCKS) return { ok: false };
      return saveBlocks(storage, [...blocks, block]);
    } catch {
      return { ok: false };
    }
  },
  updateWidgetBlock: async ([id, label, repo, workflow, branch, url, path, suffix, max], _store, storage): Promise<Result<'updateWidgetBlock'>> => {
    try {
      const blocks = await loadBlocks(storage);
      const old = blocks.find((b) => b.id === id);
      const block = old && widgetBlock({ id, kind: old.kind, label, repo, workflow, branch, url, path, suffix, max });
      if (!block) return { ok: false };
      return saveBlocks(storage, blocks.map((b) => (b.id === id ? block : b)));
    } catch {
      return { ok: false };
    }
  },
  // One step up (-1) or down (1).
  moveWidgetBlock: async ([id, step], _store, storage): Promise<Result<'moveWidgetBlock'>> => {
    try {
      const blocks = await loadBlocks(storage);
      const at = blocks.findIndex((b) => b.id === id), to = at + step;
      if (at === -1 || to < 0 || to >= blocks.length) return { ok: false };
      [blocks[at], blocks[to]] = [blocks[to], blocks[at]];
      return saveBlocks(storage, blocks);
    } catch {
      return { ok: false };
    }
  },
  removeWidgetBlock: async ([id], _store, storage): Promise<Result<'removeWidgetBlock'>> => {
    try {
      return saveBlocks(storage, (await loadBlocks(storage)).filter((b) => b.id !== id));
    } catch {
      return { ok: false };
    }
  },
  // Whether a GitHub token is kept; never the token itself.
  githubToken: (_args, store): Result<'githubToken'> => ({ set: tokenOf(store) !== '' }),
  // Keeps the token in the Keychain ('' forgets it), then writes the blocks again, unchanged, so
  // the widget's timeline reloads with it.
  setGithubToken: async ([token], store, storage): Promise<Result<'setGithubToken'>> => {
    try {
      if (token === '') store.forget(GITHUB_TOKEN);
      else store.set(GITHUB_TOKEN, token);
    } catch {
      return { ok: false };
    }
    try {
      await saveBlocks(storage, await loadBlocks(storage));
    } catch {
      // The token is kept; the widget sees it at its next reload.
    }
    return { ok: true };
  },
  // Updates, from modules/apple/Updater.swift: the latest GitHub release, and installing it.
  // Hosts without the native module (the web) have nothing to update.
  checkUpdate: async (_args, _store, _storage, native): Promise<Result<'checkUpdate'>> =>
    native?.available ? (await native.later({ op: 'check' })) as Result<'checkUpdate'> : NO_UPDATE,
  // Open at Login, from modules/apple/LoginItem.swift: macOS's login item for this app. Hosts
  // without the native module (the web) have none.
  loginItem: async (_args, _store, _storage, native): Promise<Result<'loginItem'>> =>
    native?.available ? (await native.later({ op: 'login' })) as Result<'loginItem'> : NO_LOGIN,
  setLoginItem: async ([on], _store, _storage, native): Promise<Result<'setLoginItem'>> =>
    native?.available ? (await native.later({ op: 'login', on })) as Result<'loginItem'> : NO_LOGIN,
  installUpdate: async ([url, version], _store, _storage, native): Promise<Result<'installUpdate'>> =>
    native?.available
      ? (await native.later({ op: 'install', url, version })) as Result<'installUpdate'>
      : { ok: false, message: 'Updates are installed by the Mac app.' },
  // The desktop widget's one entry: a row for each block, from the app's last reading and, for
  // GitHub and JSON blocks, the app's last answers, or asked now when those are stale. Settings
  // previews it at `date` 0: the app's answers, and a new block's asked without the deadline.
  widgetBoard: async ([date], store, storage): Promise<Result<'widgetBoard'>> => {
    const [blocks, reading] = await Promise.all([loadBlocks(storage).catch(() => []), readReading(storage)]);
    return [{ date, props: await boardProps(blocks, reading, date, tokenOf(store), fetch as unknown as Fetch, date === 0) }];
  },
};

const NO_LOGIN: Result<'loginItem'> = { available: false, enabled: false, approval: false, error: '' };

const NO_UPDATE: Result<'checkUpdate'> = {
  current: '', latest: '', available: false, notes: '', page: '', download: '', canInstall: false, error: '',
};

// The desktop widget. Settings keeps its blocks; the main window keeps the machine's reading;
// the widget's refresh (and Settings' preview) turns both into rows, asking the network for
// GitHub and JSON blocks. The refresh has 900 ms in all, its start included, so every request
// goes at once and none waits longer than FETCH_MS; a row that isn't answered in time says so.
type WidgetBlock = Result<'widgetBlocks'>[number];
type WidgetItem = Result<'widgetBoard'>[number]['props']['items'][number];
type BoardProps = Result<'widgetBoard'>[number]['props'];
// The network blocks' answers as the app last asked them, by `blockKey`, and how often it asks.
interface NetworkAnswers { at: number; every: number; items: Record<string, WidgetItem> }
interface WidgetReading { cpu: number; memory: number; pressure: string; free: string; freeShare: number; at: number; net?: NetworkAnswers | null }
type Fetch = (url: string, init: { headers: Record<string, string>; signal: AbortSignal }) => Promise<{
  ok: boolean; status: number; json(): Promise<unknown>;
}>;

const MAX_BLOCKS = 8;
// The widget's refresh has 900 ms in all; the app, and Settings' preview, wait longer.
const FETCH_MS = 600;
const APP_FETCH_MS = 10_000;
// How long past its interval the app's answers still stand in the widget.
const FRESH_MS = 90_000;
const KINDS = ['cpu', 'memory', 'disk', 'github', 'json'];
const SYSTEM_LABEL: Record<string, string> = { cpu: 'CPU', memory: 'Memory', disk: 'Disk' };
const encode = (value: unknown) => new TextEncoder().encode(JSON.stringify(value));

function tokenOf(store: { get(name: string): string | null }): string {
  try {
    return store.get(GITHUB_TOKEN) ?? '';
  } catch {
    return '';
  }
}

async function readReading(storage: Storage): Promise<WidgetReading | null> {
  try {
    const r = JSON.parse(new TextDecoder().decode(await storage.fs.readFile(WIDGET_FILE)));
    return typeof r?.at === 'number' && typeof r?.cpu === 'number' ? r : null;
  } catch {
    return null; // No reading yet ('bake', the build, passes here too).
  }
}

// A block as Settings asks for it, its text trimmed, or null when it can't be one: a GitHub
// block names its repository as owner/name, a JSON block an HTTPS address.
export function widgetBlock(b: WidgetBlock): WidgetBlock | null {
  const t = (v: unknown) => (typeof v === 'string' ? v.trim() : '');
  const block: WidgetBlock = {
    id: b.id, kind: b.kind, label: t(b.label), repo: t(b.repo).replace(/^https:\/\/github\.com\//, '').replace(/\/$/, ''),
    workflow: t(b.workflow), branch: t(b.branch), url: t(b.url), path: t(b.path), suffix: t(b.suffix),
    max: typeof b.max === 'number' && Number.isFinite(b.max) && b.max > 0 ? b.max : 0,
  };
  if (!Number.isInteger(block.id) || !KINDS.includes(block.kind)) return null;
  if (block.kind === 'github' && !/^[\w.-]+\/[\w.-]+$/.test(block.repo)) return null;
  if (block.kind === 'json' && !/^https:\/\/[^\s/]+/.test(block.url)) return null;
  return block;
}

// The blocks Settings saved; none before it saves any, so the widget starts empty.
async function loadBlocks(storage: Storage): Promise<WidgetBlock[]> {
  let kept: unknown;
  try {
    kept = JSON.parse(new TextDecoder().decode(await storage.fs.readFile(BLOCKS_FILE)));
  } catch (e) {
    if ((e as { code?: string }).code !== 'ENOENT') throw e;
    return [];
  }
  if (!Array.isArray(kept)) return [];
  return kept.map((b) => widgetBlock(b)).filter((b): b is WidgetBlock => b !== null).slice(0, MAX_BLOCKS);
}

async function saveBlocks(storage: Storage, blocks: WidgetBlock[]): Promise<Result<'saveWidget'>> {
  await storage.fs.atomicWriteFile(BLOCKS_FILE, encode(blocks));
  return { ok: true };
}

const time = (ms: number) => new Intl.DateTimeFormat(undefined, { hour: 'numeric', minute: '2-digit' }).format(new Date(ms));

// When a run last changed: its time today, else its day.
export function runTime(ms: number, now: number): string {
  if (!Number.isFinite(ms)) return '';
  const today = now > 0 && new Date(ms).toDateString() === new Date(now).toDateString();
  return today ? time(ms) : new Intl.DateTimeFormat(undefined, { month: 'short', day: 'numeric' }).format(new Date(ms));
}

const isNetwork = (b: WidgetBlock) => b.kind === 'github' || b.kind === 'json';
// What a network block's answer depends on: an edit that changes it asks again.
const blockKey = (b: WidgetBlock) => JSON.stringify([b.id, b.kind, b.label, b.repo, b.workflow, b.branch, b.url, b.path, b.suffix, b.max]);

// A network block's row, whether it was answered (a refused request, such as GitHub's 404, is an
// answer; no reply in time is not), and whether GitHub refused it: the widget reads no token (no
// shared Keychain), so a private repository's 404 there says less than the app's last answer.
async function networkItem(b: WidgetBlock, now: number, token: string, get: Fetch, signal: AbortSignal): Promise<{ item: WidgetItem; ok: boolean; refused?: boolean }> {
  try {
    const item = b.kind === 'github' ? await githubItem(b, now, token, get, signal) : await jsonItem(b, get, signal);
    return { item, ok: true, refused: b.kind === 'github' && ['Not found', 'Token refused', 'Rate limited'].includes(item.value) };
  } catch {
    const host = b.kind === 'github' ? 'GitHub' : 'the address';
    return { item: { id: `widget-${b.id}`, label: b.label || blockName(b), value: '—', detail: `Couldn’t reach ${host}`, share: -1, tint: 'gray' }, ok: false };
  }
}

const blockName = (b: WidgetBlock) =>
  b.kind === 'github' ? b.workflow || b.repo.split('/')[1] || b.repo : /^https:\/\/([^/:?#]+)/.exec(b.url)?.[1] ?? b.url;

// The widget's rows: one a block, in order. A network block shows the app's last answer while
// it is fresh (always, in Settings' `preview`), else asks now, falling back to that answer; the
// footer says when the oldest row shown was read.
export async function boardProps(
  blocks: WidgetBlock[], reading: WidgetReading | null, now: number, token: string,
  get: Fetch = fetch as unknown as Fetch, preview = false,
): Promise<BoardProps> {
  if (blocks.length === 0) return { items: [], updated: 'Add blocks to the widget in Magnitor’s Settings.', ready: false };
  const network = blocks.some(isNetwork);
  if (!reading && !network) return { items: [], updated: 'Open Magnitor to see your Mac’s load here.', ready: false };
  const net = reading?.net ?? null;
  const fresh = net !== null && (preview || (now >= net.at && now - net.at < net.every + FRESH_MS));
  // A run's time of day is said for today: in the preview, the day of the app's last reading.
  if (preview) now = reading?.at ?? 0;
  const signal = AbortSignal.timeout(preview ? APP_FETCH_MS : FETCH_MS);
  const times: number[] = [];
  const items = await Promise.all(blocks.map(async (b) => {
    if (!isNetwork(b)) {
      if (reading) times.push(reading.at);
      return systemItem(b, reading);
    }
    const kept = net?.items[blockKey(b)];
    if (kept && fresh) {
      times.push(net!.at);
      return kept;
    }
    const asked = await networkItem(b, now, token, get, signal);
    if ((!asked.ok || (asked.refused && !preview)) && kept) {
      times.push(net!.at);
      return kept;
    }
    if (!preview) times.push(now);
    return asked.item;
  }));
  const at = times.length > 0 ? Math.min(...times) : 0;
  return { items, updated: at > 0 ? `Updated ${time(at)}` : '', ready: true };
}

// CPU, memory or disk, from the main window's last reading; a dash before there is one.
export function systemItem(b: WidgetBlock, r: WidgetReading | null): WidgetItem {
  const row = { id: `widget-${b.id}`, label: b.label || SYSTEM_LABEL[b.kind] || b.kind, detail: '' };
  if (!r) return { ...row, value: '—', share: 0, tint: 'gray' };
  if (b.kind === 'cpu') return { ...row, value: `${Math.round(r.cpu)}%`, share: r.cpu / 100, tint: 'blue' };
  if (b.kind === 'memory') {
    const tint = r.pressure === 'Critical' ? 'red' : r.pressure === 'Warning' ? 'yellow' : 'green';
    return { ...row, value: `${Math.round(r.memory)}%`, share: r.memory / 100, tint };
  }
  return r.free === '' ? { ...row, value: '—', share: 0, tint: 'gray' } : { ...row, value: `${r.free} free`, share: 1 - r.freeShare, tint: 'purple' };
}

// A run's status and conclusion (GitHub's REST API) as the widget says them, and their colour.
export function runStatus(status: string, conclusion: string | null): [string, string] {
  if (status === 'in_progress') return ['Running', 'yellow'];
  if (status !== 'completed') return ['Queued', 'gray'];
  switch (conclusion) {
    case 'success': return ['Passing', 'green'];
    case 'failure': case 'timed_out': case 'startup_failure': return ['Failing', 'red'];
    case 'action_required': return ['Needs action', 'orange'];
    case 'cancelled': return ['Cancelled', 'gray'];
    case 'skipped': return ['Skipped', 'gray'];
    default: return ['Done', 'gray'];
  }
}

// A workflow's latest run: of the workflow file named, else of any in the repository, on the
// branch named, else any.
export async function githubItem(b: WidgetBlock, now: number, token: string, get: Fetch, signal: AbortSignal): Promise<WidgetItem> {
  const row = { id: `widget-${b.id}`, label: b.label || blockName(b), share: -1 };
  const query = new URLSearchParams({ per_page: '1' });
  if (b.branch !== '') query.set('branch', b.branch);
  const runs = b.workflow !== '' ? `actions/workflows/${encodeURIComponent(b.workflow)}/runs` : 'actions/runs';
  const headers: Record<string, string> = { Accept: 'application/vnd.github+json', 'X-GitHub-Api-Version': '2022-11-28' };
  if (token !== '') headers.Authorization = `Bearer ${token}`;
  const reply = await get(`https://api.github.com/repos/${b.repo}/${runs}?${query}`, { headers, signal });
  if (!reply.ok) {
    const [value, detail] = reply.status === 401 ? ['Token refused', 'Check it in Settings']
      : reply.status === 403 || reply.status === 429 ? ['Rate limited', token === '' ? 'Add a token in Settings' : 'Try again later']
        : reply.status === 404 ? ['Not found', token === '' ? 'Private? Add a token' : 'Check the name']
          : [`Error ${reply.status}`, ''];
    return { ...row, value, detail, tint: 'gray' };
  }
  const run = ((await reply.json()) as { workflow_runs?: GithubRun[] }).workflow_runs?.[0];
  if (!run) return { ...row, value: 'No runs', detail: b.branch, tint: 'gray' };
  const [value, tint] = runStatus(run.status, run.conclusion);
  const when = runTime(Date.parse(run.updated_at), now);
  return {
    ...row, label: b.label || run.name || row.label, value, tint,
    detail: [run.head_branch, when].filter((s) => s).join(' · '),
  };
}
interface GithubRun { name?: string; status: string; conclusion: string | null; head_branch?: string; updated_at: string }

// The value at a path through a JSON reply: `data.items.0.count`, or `data.items[0].count`.
export function valueAt(json: unknown, path: string): unknown {
  let at: unknown = json;
  for (const key of path.replace(/\[(\d+)\]/g, '.$1').split('.').filter((k) => k !== '')) {
    if (Array.isArray(at) && /^\d+$/.test(key)) at = at[Number(key)];
    else if (at !== null && typeof at === 'object' && Object.prototype.hasOwnProperty.call(at, key)) at = (at as Record<string, unknown>)[key];
    else return undefined;
  }
  return at;
}

// A JSON value as one short line, or null when it is a list or an object.
export function valueText(v: unknown): string | null {
  if (typeof v === 'number') return new Intl.NumberFormat(undefined, { maximumFractionDigits: 2 }).format(v);
  if (typeof v === 'string') return v.length > 40 ? `${v.slice(0, 39)}…` : v;
  if (typeof v === 'boolean') return v ? 'Yes' : 'No';
  if (v === null) return '—';
  return null;
}

// A value read from an HTTPS address, with a bar when the block gives the most it can be.
export async function jsonItem(b: WidgetBlock, get: Fetch, signal: AbortSignal): Promise<WidgetItem> {
  const row = { id: `widget-${b.id}`, label: b.label || blockName(b), share: -1, tint: '' };
  const reply = await get(b.url, { headers: { Accept: 'application/json' }, signal });
  if (!reply.ok) return { ...row, value: '—', detail: `HTTP ${reply.status}`, tint: 'gray' };
  let body: unknown;
  try {
    body = await reply.json();
  } catch (e) {
    if ((e as { name?: string }).name === 'AbortError' || (e as { name?: string }).name === 'TimeoutError') throw e;
    return { ...row, value: '—', detail: 'Not JSON', tint: 'gray' };
  }
  const v = valueAt(body, b.path);
  const text = v === undefined ? null : valueText(v);
  if (text === null) return { ...row, value: '—', detail: v === undefined ? 'Not in the reply' : 'Not a single value', tint: 'gray' };
  const value = b.suffix === '' ? text : /^[%°]/.test(b.suffix) ? `${text}${b.suffix}` : `${text} ${b.suffix}`;
  const share = b.max > 0 && typeof v === 'number' ? Math.max(0, Math.min(1, v / b.max)) : -1;
  return { ...row, value, detail: '', share, tint: share >= 0 ? 'blue' : '' };
}

export const answer: TypeScriptAnswer = (source, args, store, storage, native) =>
  sources[source](args, store, storage, native);
