import { chosenSeasons } from '#lib/items.ts';
import { session } from '#lib/session.ts';
import { ApiError, pickSeason, unwrap, type Schemas } from '@kinovna/core';
import { error } from '@sveltejs/kit';
import type { PageLoad } from './$types';

type Summary = Schemas['ItemSummaryDto'];

export const load: PageLoad = async ({ params, parent, depends }) => {
	depends(`kinovna:item:${params.id}`);
	await parent();
	const children = (id: string) => unwrap(session.client.GET('/api/v1/items/{id}/children', { params: { path: { id } } }));
	try {
		const path = { params: { path: { id: params.id } } };
		// extension actions are optional: an unavailable extension must not break the page
		const [item, actions, trackActions] = await Promise.all([
			unwrap(session.client.GET('/api/v1/items/{id}', path)),
			unwrap(session.client.GET('/api/v1/items/{id}/actions', path)).catch(() => []),
			unwrap(session.client.GET('/api/v1/items/{id}/track-actions', path)).catch(() => [])
		]);
		let seasons: Summary[] = [];
		let episodes: Summary[] = [];
		let seasonId: string | null = null;
		if (item.kind === 'series') {
			seasons = await children(item.id);
			// the season picked before on this page, otherwise where the user left off (pickSeason), specials only
			// when there is nothing else
			const chosen = chosenSeasons.get(item.id);
			seasonId = seasons.find((s) => s.id === chosen)?.id ?? pickSeason(seasons)?.id ?? null;
			if (seasonId) episodes = await children(seasonId);
		} else if (item.kind === 'season') {
			episodes = await children(item.id);
		}
		return { item, seasons, episodes, seasonId, actions, trackActions };
	} catch (e) {
		if (e instanceof ApiError) error(e.status, e.message);
		throw e;
	}
};
