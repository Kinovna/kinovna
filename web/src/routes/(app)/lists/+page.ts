import { session } from '#lib/session.ts';
import { ApiError, unwrap } from '@kinovna/core';
import { error } from '@sveltejs/kit';
import type { PageLoad } from './$types';

export const load: PageLoad = async ({ parent, depends }) => {
	depends('kinovna:lists');
	await parent();
	try {
		return { lists: await unwrap(session.client.GET('/api/v1/me/lists')) };
	} catch (e) {
		if (e instanceof ApiError) error(e.status, e.message);
		throw e;
	}
};
