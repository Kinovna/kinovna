import { session } from '#lib/session.ts';
import { ApiError, unwrap } from '@kinovna/core';
import { error } from '@sveltejs/kit';
import type { PageLoad } from './$types';

export const load: PageLoad = async ({ parent, depends }) => {
	await parent();
	depends('kinovna:tasks');
	try {
		return { tasks: await unwrap(session.client.GET('/api/v1/admin/tasks')) };
	} catch (e) {
		if (e instanceof ApiError) error(e.status, e.message);
		throw e;
	}
};
