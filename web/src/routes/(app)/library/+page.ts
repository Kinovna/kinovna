import { listQuery, withRememberedSort } from '#lib/library.ts';
import { session } from '#lib/session.ts';
import { unwrap } from '@kinovna/core';
import { redirect } from '@sveltejs/kit';
import type { PageLoad } from './$types';

export const load: PageLoad = async ({ url, parent }) => {
	await parent();
	// the left menu opens the list without a sort: use the one chosen last time
	const remembered = withRememberedSort(url);
	if (remembered) redirect(307, remembered.pathname + remembered.search);
	const kind = url.searchParams.get('kind');
	const [page, genres] = await Promise.all([
		unwrap(session.client.GET('/api/v1/items', { params: { query: listQuery(url) } })),
		// genres of the current tab (movies / series / all); the list works without them
		unwrap(
			session.client.GET('/api/v1/genres', { params: { query: { kind: kind === 'movie' || kind === 'series' ? kind : undefined } } })
		).catch(() => [])
	]);
	return { page, genres };
};
