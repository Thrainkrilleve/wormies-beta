<script lang="ts">
	// Keeps a long-open tab on the current release. Mounted once in the root layout; draws
	// nothing but a toast. What it decides is in `$lib/update`.
	//
	// Two signs of a new release: SvelteKit's own (the web build's `version.json`, polled
	// every few minutes and asked again whenever a socket comes back after a drop), and the
	// API's `version` from `/api/instance`, compared with the one the page loaded with.
	import { beforeNavigate } from '$app/navigation';
	import { updated } from '$app/state';
	import { useQueryClient } from '@tanstack/svelte-query';
	import { untrack } from 'svelte';
	import { toast } from 'svelte-sonner';

	import { api } from '$lib/api/client';
	import {
		inCooldown,
		isEditing,
		lastAutoReload,
		markAutoReload,
		nextStep,
		versionChanged,
	} from '$lib/update';
	import { onAnyReconnect } from '$lib/ws';

	let { version = null }: { version?: string | null } = $props();

	const TOAST_ID = 'new-version';
	/** How often a pending reload looks again for a quiet moment. */
	const TICK_MS = 1_000;
	/** A socket can come back before the web container does: ask once more a little later. */
	const RECHECK_MS = 20_000;
	/** Coming back to the tab asks again, but not more often than this. */
	const VISIBLE_CHECK_MS = 60_000;

	const client = useQueryClient();
	// The release the page loaded with. Read once: a later layout load must not move it.
	const loaded = untrack(() => version);

	let noticedAt: number | null = null;
	let urgent = false;
	let ticker: ReturnType<typeof setInterval> | null = null;
	let lastCheck = 0;

	function reloadNow() {
		markAutoReload(sessionStorage, Date.now());
		location.reload();
	}

	function busy(): boolean {
		return isEditing(document) || client.isMutating() > 0;
	}

	function tick() {
		if (noticedAt === null) return;
		const step = nextStep({
			noticedAt,
			now: Date.now(),
			busy: busy(),
			hidden: document.visibilityState === 'hidden',
			urgent,
			lastAutoReload: lastAutoReload(sessionStorage),
		});
		if (step === 'wait') return;
		if (ticker) clearInterval(ticker);
		ticker = null;
		if (step === 'reload') {
			reloadNow();
			return;
		}
		// Reloaded only a moment ago and still not current: leave it to the user.
		toast.info('A new version is available', {
			id: TOAST_ID,
			description: 'Reload the page to use it.',
			duration: Number.POSITIVE_INFINITY,
			action: { label: 'Reload', onClick: () => location.reload() },
		});
	}

	/** A new release is out (or this page's code is): announce it and wait for a quiet moment. */
	function notice(brokenPage = false) {
		urgent ||= brokenPage;
		if (noticedAt !== null) {
			tick();
			return;
		}
		noticedAt = Date.now();
		toast.info('A new version is available', {
			id: TOAST_ID,
			description: 'Reloading in a moment, once nothing is being edited.',
			duration: Number.POSITIVE_INFINITY,
			action: { label: 'Reload now', onClick: reloadNow },
		});
		ticker = setInterval(tick, TICK_MS);
		tick();
	}

	async function check() {
		if (noticedAt !== null) return;
		lastCheck = Date.now();
		const [web, current] = await Promise.all([
			updated.check().catch(() => false),
			api
				.instance()
				.then((i) => i.version)
				.catch(() => null),
		]);
		if (web || versionChanged(loaded, current)) notice();
	}

	// SvelteKit's poll, or any check above, found a new web build.
	$effect(() => {
		if (updated.current) untrack(() => notice());
	});

	$effect(() => {
		let recheck: ReturnType<typeof setTimeout> | null = null;
		const stopListening = onAnyReconnect(() => {
			void check();
			if (recheck) clearTimeout(recheck);
			recheck = setTimeout(() => void check(), RECHECK_MS);
		});
		const onVisible = () => {
			if (document.visibilityState === 'visible' && Date.now() - lastCheck > VISIBLE_CHECK_MS)
				void check();
		};
		// The old build's chunks are gone from the server: whatever failed to load will keep
		// failing until the page is the new build.
		// Unless the tab has just reloaded for this already: then the error stands, and the
		// toast asks.
		const onPreloadError = (event: Event) => {
			if (!inCooldown(lastAutoReload(sessionStorage), Date.now())) event.preventDefault();
			notice(true);
		};
		document.addEventListener('visibilitychange', onVisible);
		window.addEventListener('vite:preloadError', onPreloadError);
		return () => {
			stopListening();
			if (recheck) clearTimeout(recheck);
			if (ticker) clearInterval(ticker);
			document.removeEventListener('visibilitychange', onVisible);
			window.removeEventListener('vite:preloadError', onPreloadError);
		};
	});

	// Going to another page is a moment nothing is being edited: load it from the server,
	// as the new build, rather than with the old code.
	beforeNavigate(({ willUnload, to }) => {
		if ((noticedAt !== null || updated.current) && !willUnload && to?.url) {
			location.href = to.url.href;
		}
	});
</script>
