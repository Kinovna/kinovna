import { session } from '#lib/session.ts';
import { ApiError, unwrap } from '@kinovna/core';
import { error } from '@sveltejs/kit';
import type { PageLoad } from './$types';

export const load: PageLoad = async ({ params, parent, depends }) => {
	depends(`kinovna:person:${params.id}`);
	await parent();
	try {
		return { person: await unwrap(session.client.GET('/api/v1/people/{id}', { params: { path: { id: params.id } } })) };
	} catch (e) {
		if (e instanceof ApiError) error(e.status, e.message);
		throw e;
	}
};
