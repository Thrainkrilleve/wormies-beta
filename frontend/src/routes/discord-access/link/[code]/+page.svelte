<script lang="ts">
	// The page `/link` points at. Confirming while signed in links the Discord user and
	// grants the configured role on maps that opted in.
	import { page } from '$app/state';
	import { api } from '$lib/api/client';
	import { Button } from '$lib/components/ui/button';
	import * as Card from '$lib/components/ui/card';

	const code = $derived(page.data.code as string);
	let busy = $state(false);
	let message = $state('');

	async function confirm() {
		busy = true;
		message = '';
		try {
			const result = await api.confirmDiscordAccess(code);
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
	</Card.Content>
</Card.Root>
