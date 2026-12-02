import { redirect } from '@sveltejs/kit';

import { instance, referenceCounts } from '$lib/server/api';

// The landing page states what this install knows, so the numbers come from its own
// database rather than being written into the page.
//
// An Alliance Auth install has no landing page: everyone who may use it already knows what
// it is, so `/` is the maps for a pilot who is signed in and sign-in for one who is not.
// With EVE SSO beside it, sign-in is the page that offers both.
export async function load(event) {
	const deployment = await instance(event);
	if (deployment?.auth.provider === 'allianceauth') {
		const { me } = await event.parent();
		redirect(303, me ? '/maps' : '/login');
	}
	return {
		reference: await referenceCounts(event),
		seo: {
			description:
				"Wormhole mapping and tracking for EVE Online. One live chain map for your corp, open source and self-hosted: signatures, connection mass and lifetime, and everyone's position from ESI.",
		},
	};
}
