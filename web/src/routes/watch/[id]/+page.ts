import { ensureCapabilities } from '#lib/capabilities.ts';
import { unlockWithPin } from '#lib/parental.ts';
import { session } from '#lib/session.ts';
import { ApiError, formatDate, isAccessExpired, isPinRequired, t, unwrap } from '@kinovna/core';
import { confirm } from '@kinovna/ui';
import { error, redirect } from '@sveltejs/kit';
import type { PageLoad } from './$types';

function int(value: string | null): number | null {
	const n = value === null ? NaN : Number(value);
	return Number.isInteger(n) ? n : null;
}

/** `?file=` version, `?audio=` stream index, `?sub=` track ref or `off`, `?t=` start in ms. */
export const load: PageLoad = async ({ params, url, parent }) => {
	await parent();
	await ensureCapabilities();
	const q = url.searchParams;
	const planFor = () =>
		unwrap(
			session.client.POST('/api/v1/playback/plan', {
				body: {
					media_item_id: params.id,
					media_file_id: q.get('file'),
					audio_stream: int(q.get('audio')),
					subtitle: q.get('sub'),
					start_ms: int(q.get('t'))
				}
			})
		);
	/** Access (subscription) expired: offers an extension, otherwise back to the title detail. */
	async function expired(): Promise<never> {
		await session.refresh().catch(() => {});
		const date = formatDate(session.access?.until);
		const link = session.access?.renew_link;
		const renew = await confirm({
			title: t('access.expiredTitle'),
			message: link ? t('access.expiredText', { date }) : t('access.expiredNoLink', { date }),
			confirmLabel: link ? t('access.renew') : undefined
		});
		redirect(303, renew && link ? link : `/items/${params.id}`);
	}
	/** Playback plan; a title locked by the parental lock is first unlocked with a PIN. */
	async function playable() {
		try {
			return await planFor();
		} catch (e) {
			if (isAccessExpired(e)) return expired();
			if (!isPinRequired(e)) throw e;
			// PIN entry cancelled: back to the title detail
			if (!(await unlockWithPin(params.id))) redirect(303, `/items/${params.id}`);
			return planFor();
		}
	}
	try {
		const [item, plan] = await Promise.all([
			unwrap(session.client.GET('/api/v1/items/{id}', { params: { path: { id: params.id } } })),
			playable()
		]);
		// extension actions (Report a problem...) are optional: an unavailable extension does not hold up playback
		const actions = await unwrap(session.client.GET('/api/v1/items/{id}/actions', { params: { path: { id: params.id } } })).catch(
			() => []
		);
		return { item, plan, actions };
	} catch (e) {
		if (e instanceof ApiError) error(e.status, e.message);
		throw e;
	}
};
