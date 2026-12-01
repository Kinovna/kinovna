import { session } from '#lib/session.ts';
import { ApiError, unwrap } from '@kinovna/core';
import { error } from '@sveltejs/kit';
import type { PageLoad } from './$types';

/** `?root=` limits the queue to one storage folder, `?dismissed=1` includes dismissed files. */
export const load: PageLoad = async ({ url, parent, depends }) => {
	depends('kinovna:pending');
	await parent();
	const rootId = url.searchParams.get('root') ?? undefined;
	const dismissed = url.searchParams.get('dismissed') === '1';
	try {
		const files = await unwrap(
			session.client.GET('/api/v1/admin/pending', { params: { query: { root_id: rootId, dismissed } } })
		);
		return { files, rootId, dismissed };
	} catch (e) {
		if (e instanceof ApiError) error(e.status, e.message);
		throw e;
	}
};
