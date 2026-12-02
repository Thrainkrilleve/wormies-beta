// @vitest-environment jsdom
import { afterEach, describe, expect, it } from 'vitest';

import {
	RELOAD_COOLDOWN_MS,
	RELOAD_KEY,
	RELOAD_NOTICE_MS,
	inCooldown,
	isEditing,
	lastAutoReload,
	markAutoReload,
	nextStep,
	versionChanged,
	type ReloadMoment,
} from './update';

const NOW = 1_000_000_000;

function moment(over: Partial<ReloadMoment> = {}): ReloadMoment {
	return {
		noticedAt: NOW,
		now: NOW,
		busy: false,
		hidden: false,
		urgent: false,
		lastAutoReload: null,
		...over,
	};
}

describe('nextStep', () => {
	it('shows the notice first, then reloads', () => {
		expect(nextStep(moment())).toBe('wait');
		expect(nextStep(moment({ now: NOW + RELOAD_NOTICE_MS - 1 }))).toBe('wait');
		expect(nextStep(moment({ now: NOW + RELOAD_NOTICE_MS }))).toBe('reload');
	});

	it('waits for as long as someone is in the middle of something', () => {
		expect(nextStep(moment({ now: NOW + 60 * 60_000, busy: true }))).toBe('wait');
		expect(nextStep(moment({ busy: true, urgent: true }))).toBe('wait');
		expect(nextStep(moment({ busy: true, hidden: true }))).toBe('wait');
	});

	// Nobody is looking at a background tab, and a page missing its own code is already
	// broken: neither is worth the notice period.
	it('reloads at once in the background, or when the page is already broken', () => {
		expect(nextStep(moment({ hidden: true }))).toBe('reload');
		expect(nextStep(moment({ urgent: true }))).toBe('reload');
	});

	// A server flipping between two builds, or assets that stay missing after a reload,
	// must not keep a tab reloading.
	it('never reloads on its own twice in a row', () => {
		const just = NOW - 1_000;
		expect(nextStep(moment({ now: NOW + RELOAD_NOTICE_MS, lastAutoReload: just }))).toBe('ask');
		expect(nextStep(moment({ urgent: true, lastAutoReload: just }))).toBe('ask');
		expect(nextStep(moment({ hidden: true, lastAutoReload: just }))).toBe('ask');
		const longAgo = NOW - RELOAD_COOLDOWN_MS;
		expect(nextStep(moment({ urgent: true, lastAutoReload: longAgo }))).toBe('reload');
	});
});

describe('inCooldown', () => {
	it('lasts the cooldown from the last automatic reload', () => {
		expect(inCooldown(null, NOW)).toBe(false);
		expect(inCooldown(NOW, NOW + RELOAD_COOLDOWN_MS - 1)).toBe(true);
		expect(inCooldown(NOW, NOW + RELOAD_COOLDOWN_MS)).toBe(false);
	});
});

describe('versionChanged', () => {
	it('is a different release on both sides', () => {
		expect(versionChanged('0.1.6', '0.1.7')).toBe(true);
		expect(versionChanged('0.1.7', '0.1.7')).toBe(false);
	});

	it('is never a missing answer', () => {
		expect(versionChanged(null, '0.1.7')).toBe(false);
		expect(versionChanged('0.1.6', null)).toBe(false);
		expect(versionChanged(null, null)).toBe(false);
	});
});

describe('isEditing', () => {
	afterEach(() => {
		document.body.innerHTML = '';
	});

	function focus(html: string): void {
		document.body.innerHTML = html;
		(document.body.querySelector('[data-focus]') as HTMLElement).focus();
	}

	it('is not a page at rest', () => {
		document.body.innerHTML = '<button>Add</button><input type="text">';
		expect(isEditing(document)).toBe(false);
	});

	it('is an open dialog', () => {
		document.body.innerHTML = '<div role="dialog">Rename</div>';
		expect(isEditing(document)).toBe(true);
		document.body.innerHTML = '<div role="alertdialog">Delete?</div>';
		expect(isEditing(document)).toBe(true);
	});

	it('is the focus in a field that takes text', () => {
		focus('<input type="text" data-focus>');
		expect(isEditing(document)).toBe(true);
		focus('<textarea data-focus></textarea>');
		expect(isEditing(document)).toBe(true);
		focus('<select data-focus><option>a</option></select>');
		expect(isEditing(document)).toBe(true);
		focus('<div contenteditable="true"><span tabindex="0" data-focus>x</span></div>');
		expect(isEditing(document)).toBe(true);
	});

	it('is not the focus on something that only takes a click', () => {
		focus('<input type="checkbox" data-focus>');
		expect(isEditing(document)).toBe(false);
		focus('<button data-focus>Save</button>');
		expect(isEditing(document)).toBe(false);
	});
});

describe('the reload mark', () => {
	afterEach(() => {
		sessionStorage.clear();
	});

	it('remembers when the tab last reloaded itself', () => {
		expect(lastAutoReload(sessionStorage)).toBeNull();
		markAutoReload(sessionStorage, NOW);
		expect(lastAutoReload(sessionStorage)).toBe(NOW);
	});

	it('takes nonsense, or no storage at all, as never', () => {
		sessionStorage.setItem(RELOAD_KEY, 'soon');
		expect(lastAutoReload(sessionStorage)).toBeNull();
		expect(lastAutoReload(undefined)).toBeNull();
		const refusing = {
			getItem: () => {
				throw new Error('denied');
			},
			setItem: () => {
				throw new Error('denied');
			},
		} as unknown as Storage;
		expect(lastAutoReload(refusing)).toBeNull();
		expect(() => markAutoReload(refusing, NOW)).not.toThrow();
	});
});
