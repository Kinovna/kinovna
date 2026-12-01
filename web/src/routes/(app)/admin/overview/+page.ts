import { session } from '#lib/session.ts';
import { unwrap } from '@kinovna/core';
import type { PageLoad } from './$types';

export const load: PageLoad = async ({ parent, depends }) => {
	depends('kinovna:overview');
	await parent();
	return { overview: await unwrap(session.client.GET('/api/v1/admin/overview')) };
};
