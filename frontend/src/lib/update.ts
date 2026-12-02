// Picking up a new release in a tab that stays open for hours. A deploy restarts the
// containers, so the sockets drop and come back; the page then asks whether what it is
// running is still what the server ships, and reloads itself when it is not. Gently: after
// a short notice, never while someone is typing or has a dialog open, and never twice in a
// row on its own, so a server flipping between two builds cannot trap a tab in a loop.
//
// The decisions are here, without Svelte, so they can be tested; `UpdateWatcher.svelte`
// wires them to the sockets, the toast and the page.

/** How long the "new version" toast shows before the page reloads. */
export const RELOAD_NOTICE_MS = 10_000;
/** After an automatic reload, how long before another one may happen without asking. */
export const RELOAD_COOLDOWN_MS = 10 * 60_000;
/** Where the time of the last automatic reload is kept: per tab, gone with it. */
export const RELOAD_KEY = 'wormies:auto-reload-at';

export type ReloadStep =
	/** Not yet: the notice is still showing, or the user is in the middle of something. */
	| 'wait'
	/** Now. */
	| 'reload'
	/** This tab reloaded itself only a moment ago: leave it to the user's button. */
	| 'ask';

export interface ReloadMoment {
	/** When the new version was noticed. */
	noticedAt: number;
	now: number;
	/** Typing, a dialog open, or a write still on its way to the server. */
	busy: boolean;
	/** The tab is in the background, where a reload disturbs nobody. */
	hidden: boolean;
	/** The page is already broken (a chunk of the old build is gone): no notice period. */
	urgent: boolean;
	/** When this tab last reloaded itself, if it did. */
	lastAutoReload: number | null;
}

/** Whether this tab reloaded itself too recently to do it again without asking. */
export function inCooldown(lastAutoReload: number | null, now: number): boolean {
	return lastAutoReload !== null && now - lastAutoReload < RELOAD_COOLDOWN_MS;
}

/** What to do about a new version, asked again every second or so until it says reload. */
export function nextStep(m: ReloadMoment): ReloadStep {
	if (inCooldown(m.lastAutoReload, m.now)) return 'ask';
	if (m.busy) return 'wait';
	if (m.urgent || m.hidden) return 'reload';
	return m.now - m.noticedAt >= RELOAD_NOTICE_MS ? 'reload' : 'wait';
}

/**
 * Whether the server now runs a different release than the one the page loaded with. An
 * answer that is missing on either side (the server was down, or an older one that does not
 * say) is no reason to reload.
 */
export function versionChanged(loaded: string | null, current: string | null): boolean {
	return loaded !== null && current !== null && loaded !== current;
}

// Inputs that only take a click: focusing one is not typing into it.
const NOT_TYPING = new Set([
	'button',
	'checkbox',
	'color',
	'file',
	'image',
	'radio',
	'range',
	'reset',
	'submit',
]);

/**
 * Whether reloading now would throw away something in hand: a dialog is open, or the focus
 * is in a field that takes text.
 */
export function isEditing(doc: Document): boolean {
	if (doc.querySelector('[role="dialog"], [role="alertdialog"], dialog[open]')) return true;
	const el = doc.activeElement;
	if (!el || el === doc.body) return false;
	if (el instanceof HTMLTextAreaElement || el instanceof HTMLSelectElement) return true;
	if (el instanceof HTMLInputElement) return !NOT_TYPING.has(el.type);
	return el.closest('[contenteditable]:not([contenteditable="false"])') !== null;
}

/** When this tab last reloaded itself, or null. Storage that refuses is taken as never. */
export function lastAutoReload(storage: Storage | undefined): number | null {
	try {
		const raw = storage?.getItem(RELOAD_KEY);
		const at = raw ? Number(raw) : NaN;
		return Number.isFinite(at) ? at : null;
	} catch {
		return null;
	}
}

export function markAutoReload(storage: Storage | undefined, now: number): void {
	try {
		storage?.setItem(RELOAD_KEY, String(now));
	} catch {
		// Without storage the cooldown cannot hold, but the reload is still right.
	}
}
