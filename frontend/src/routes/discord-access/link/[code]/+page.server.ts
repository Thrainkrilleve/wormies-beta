import { redirect } from '@sveltejs/kit';

import { offline } from '$lib/server/load-errors';
import type { PageServerLoad } from './$types';

export const load: PageServerLoad = async (event) => {
	const { me, offline: down } = await event.parent();
	if (down) offline();
	if (!me) redirect(302, `/login?return_to=${encodeURIComponent(event.url.pathname)}`);
	return { code: event.params.code, seo: { title: 'Link Discord' } };
};
