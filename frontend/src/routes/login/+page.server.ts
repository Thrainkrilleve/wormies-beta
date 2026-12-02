import { redirect } from '@sveltejs/kit';

import { instance } from '$lib/server/api';

// Only a path on this site may be returned to.
function localPath(value: string | null): string | null {
	return value && value.startsWith('/') && !value.startsWith('//') ? value : null;
}

// With Alliance Auth, signing in is Alliance Auth's own page, so this one is passed straight
// through. It stays for the two cases with something to say: a character that was refused,
// and a pilot who just signed out (Alliance Auth still has its session, and going straight
// back would sign them in again).
export async function load(event) {
	const deployment = await instance(event);
	const allianceAuth = deployment?.auth.provider === 'allianceauth';
	if (allianceAuth) {
		const params = event.url.searchParams;
		const returnTo = localPath(params.get('return_to'));
		const { me } = await event.parent();
		if (me) redirect(303, returnTo ?? '/maps');
		if (!params.has('refused') && !params.has('signed_out')) {
			redirect(
				303,
				returnTo ? `/auth/login?return_to=${encodeURIComponent(returnTo)}` : '/auth/login',
			);
		}
	}
	return { allianceAuth };
}
