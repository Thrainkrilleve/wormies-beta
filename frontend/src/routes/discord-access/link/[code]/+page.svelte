<script lang="ts">
	// The page `/link` points at. Confirming while signed in links the Discord user and
	// grants the configured role on maps that opted in.
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import { api } from '$lib/api/client';
	import type { DiscordAccessMap } from '$lib/api/types/DiscordAccessMap';
	import { mapPath } from '$lib/map/slug';
	import { Button } from '$lib/components/ui/button';
	import * as Card from '$lib/components/ui/card';

	const code = $derived(page.data.code as string);
	let busy = $state(false);
	let message = $state('');
	let maps = $state<DiscordAccessMap[]>([]);

	async function confirm() {
		busy = true;
		message = '';
		try {
			const result = await api.confirmDiscordAccess(code);
			// One map grants access from Discord: that is where the person was going.
			if (result.grants > 0 && result.maps.length === 1) {
				await goto(mapPath(result.maps[0]));
				return;
			}
			maps = result.grants > 0 ? result.maps : [];
			message =
				result.grants === 0
					? 'Linked. No map is granting access from Discord yet.'
					: `Linked. Access was granted on ${result.grants} character ${result.grants === 1 ? 'entry' : 'entries'}.`;
		} catch {
			message = 'That link could not be used. Ask for a new /link in Discord.';
		} finally {
			busy = false;
		}
	}
</script>

<Card.Root class="mx-auto mt-16 max-w-md">
	<Card.Header>
		<Card.Title>Link Discord</Card.Title>
		<Card.Description>
			This connects the Discord user who asked for the link to the account you are signed in with,
			and grants map access where a manager has allowed it.
		</Card.Description>
	</Card.Header>
	<Card.Content class="flex flex-col gap-3">
		<Button onclick={confirm} disabled={busy}>Confirm link</Button>
		{#if message}
			<p>{message}</p>
		{/if}
		{#if maps.length > 0}
			<ul class="flex flex-col gap-1">
				{#each maps as map (map.id)}
					<li><a class="underline" href={mapPath(map)}>{map.name}</a></li>
				{/each}
			</ul>
		{/if}
	</Card.Content>
</Card.Root>
