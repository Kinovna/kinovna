/** Query parameters of the library list that come from the URL. */
export const FILTER_PARAMS = ['kind', 'q', 'sort', 'genre', 'person', 'resolution', 'hdr', 'audio_lang', 'subtitle_lang'] as const;

export { defaultDescending } from '@kinovna/core';

/** `GET /items` query from the page URL. */
export function listQuery(url: { searchParams: { get(name: string): string | null } }, cursor?: string) {
	const get = (name: string) => url.searchParams.get(name) ?? undefined;
	return {
		kind: get('kind'),
		q: get('q'),
		sort: get('sort'),
		order: get('order'),
		genre: get('genre'),
		person: get('person'),
		resolution: get('resolution'),
		hdr: get('hdr'),
		audio_lang: get('audio_lang'),
		subtitle_lang: get('subtitle_lang'),
		limit: 60,
		cursor
	};
}

/** Last sort of the library list (the left menu links open the list without `?sort=`). */
const SORT_KEY = 'kinovna.library.sort';

interface SavedSort {
	sort: string | null;
	order: string | null;
}

/** Remembers the sort chosen on the library page. */
export function rememberSort(url: URL) {
	const saved: SavedSort = { sort: url.searchParams.get('sort'), order: url.searchParams.get('order') };
	globalThis.localStorage?.setItem(SORT_KEY, JSON.stringify(saved));
}

/** URL with the remembered sort when the list is opened without one; `null` = keep the URL. */
export function withRememberedSort(url: URL): URL | null {
	if (url.searchParams.has('sort') || url.searchParams.has('order')) return null;
	let saved: SavedSort | null = null;
	try {
		saved = JSON.parse(globalThis.localStorage?.getItem(SORT_KEY) ?? 'null');
	} catch {
		return null;
	}
	if (!saved || (!saved.sort && !saved.order)) return null;
	const next = new URL(url.href);
	if (saved.sort) next.searchParams.set('sort', saved.sort);
	if (saved.order) next.searchParams.set('order', saved.order);
	return next;
}
