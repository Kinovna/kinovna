// Presentation helpers for library content shared by all web-based clients (web, desktop, TV):
// home blocks, card texts, sorting defaults, versions, people and language names.

import { unwrap, type KinovnaClient, type Schemas } from '@kinovna/api-client';
import { formatBytes, formatRating } from './format';
import { i18n, t } from './i18n.svelte';

type Summary = Schemas['ItemSummaryDto'];

// ---- Home (server-driven blocks) ----

export interface BlockItem {
	item_id: string;
	progress?: number;
	badge?: string;
}

export type HomeBlock =
	| { id: string; type: 'row'; title: string; style: 'poster' | 'landscape'; items: BlockItem[]; /** "Show all" */ link?: string | null }
	| { id: string; type: 'grid'; title: string; items: BlockItem[] }
	| { id: string; type: 'banner'; item_id: string; title?: string | null; text?: string | null }
	| { id: string; type: 'feature'; item_id: string; title?: string | null; text?: string | null; tags?: string[] }
	| {
			id: string;
			type: 'countdown';
			title: string;
			/** RFC 3339 */
			at: string;
			text?: string | null;
			ended_text?: string | null;
			item_id?: string | null;
			image_url?: string | null;
	  }
	| { id: string; type: 'notice'; title?: string | null; text: string };

const KNOWN_BLOCKS = new Set(['row', 'grid', 'banner', 'feature', 'countdown', 'notice']);

/** Blocks this client can render; unknown types are skipped silently. */
export function knownBlocks(blocks: Record<string, unknown>[]): HomeBlock[] {
	return blocks.filter((b) => typeof b.type === 'string' && KNOWN_BLOCKS.has(b.type)) as unknown as HomeBlock[];
}

// ---- Library ----

/** Default direction of a sort (title ascending; year, added and rating descending). */
export function defaultDescending(sort: string | null): boolean {
	return sort === 'year' || sort === 'added' || sort === 'rating';
}

// ---- Cards ----

/** "S1E2" of an episode, `null` for anything else (summary or full item). */
export function episodeCode(item: Pick<Summary, 'kind' | 'season_number' | 'episode_number'>): string | null {
	if (item.kind !== 'episode') return null;
	return `${t('item.seasonShort', { number: item.season_number ?? '?' })}${t('item.episodeShort', { number: item.episode_number ?? '?' })}`;
}

/** Title and subtitle of a card: episodes show their series first. */
/**
 * Season to open in the series detail: where the user left off. The last (highest)
 * partially watched season if anything remains in it; if it is finished, the nearest next season
 * with unwatched episodes. Nothing partially watched = the first one. Specials (season 0) only without other seasons.
 */
export function pickSeason<T extends Pick<Summary, 'season_number' | 'user_data'>>(seasons: T[]): T | null {
	const regular = seasons.filter((s) => (s.season_number ?? 0) > 0);
	const pool = regular.length ? regular : seasons;
	const unwatched = (s: T) => (s.user_data?.unwatched_count ?? 0) > 0;
	let last = -1;
	pool.forEach((s, i) => {
		if (s.user_data?.started) last = i;
	});
	if (last < 0) return pool[0] ?? null;
	if (unwatched(pool[last])) return pool[last];
	return pool.slice(last + 1).find(unwatched) ?? pool[last];
}

export function cardText(item: Summary): { title: string; subtitle: string } {
	if (item.kind === 'episode') {
		return { title: item.series_title ?? item.title, subtitle: [episodeCode(item), item.title].filter(Boolean).join(' · ') };
	}
	const kind = item.kind === 'series' ? t('item.kind.series') : null;
	const rating = item.rating != null ? `★ ${formatRating(item.rating)}` : null;
	return { title: item.title, subtitle: [item.year, kind, rating].filter(Boolean).join(' · ') };
}

// ---- Versions ----

/** Name of a version: its label, otherwise the resolution or the container. */
export function versionName(v: Schemas['VersionDto']): string {
	return v.label ?? v.resolution_class ?? v.container?.toUpperCase() ?? t('player.version');
}

/** Picker options: automatic choice first (`null`), then playable versions with their tags and size. */
export function versionOptions(versions: Schemas['VersionDto'][]): { value: string | null; label: string; hint?: string }[] {
	return [
		{ value: null, label: t('player.versionAuto'), hint: t('player.versionAutoHint') },
		...versions
			.filter((v) => v.status === 'ok')
			.map((v) => ({
				value: v.id,
				label: versionName(v),
				hint: [v.remote ? t('item.remote') : null, ...v.badges.slice(0, 3), v.size ? formatBytes(v.size) : null].filter(Boolean).join(' · ')
			}))
	];
}

/** Remembers the version "Play" uses (for a series all its episodes), `null` = automatic. */
export async function choosePreferredVersion(client: KinovnaClient, itemId: string, fileId: string | null): Promise<void> {
	await unwrap(client.PUT('/api/v1/items/{id}/preferred-version', { params: { path: { id: itemId } }, body: { media_file_id: fileId } }));
}

// ---- Lists ----

/** Display name of a list: favorites and watchlist are translated, custom lists keep their name. */
export function listName(list: Pick<Schemas['ListDto'], 'kind' | 'name'>): string {
	if (list.kind === 'favorites') return t('lists.favorites');
	if (list.kind === 'watchlist') return t('lists.watchlist');
	return list.name;
}

// ---- People ----

/** Translated job of a crew member (`Director` → "Režie" in the Czech UI); unknown jobs stay as they are. */
export function jobLabel(job: string): string {
	const key = `people.job.${job.toLowerCase().split(' ').join('_')}`;
	return i18n.has(key) ? t(key) : job;
}

/** Crew grouped by job in the order the server sends (most important jobs first). */
export function crewByJob(crew: Schemas['CrewDto'][]): { job: string; people: Schemas['CrewDto'][] }[] {
	const groups: { job: string; people: Schemas['CrewDto'][] }[] = [];
	for (const member of crew) {
		const group = groups.find((g) => g.job === member.job);
		if (group) group.people.push(member);
		else groups.push({ job: member.job, people: [member] });
	}
	return groups;
}

/** What a person did in a title: character names and crew jobs ("Paul Atreides · Režie" in the Czech UI). */
export function rolesLabel(roles: Schemas['PersonRoleDto'][]): string {
	return roles
		.map((r) => (r.kind === 'cast' ? (r.character ?? t('people.actor')) : jobLabel(r.job ?? '')))
		.filter(Boolean)
		.join(' · ');
}

/** Initials for a person without a photo. */
export function initials(name: string): string {
	return name
		.split(/\s+/)
		.filter(Boolean)
		.slice(0, 2)
		.map((part) => part[0]?.toUpperCase() ?? '')
		.join('');
}

// ---- Languages ----

/** ISO 639-2/B codes offered in language filters and track editing. */
export const LANGUAGE_CODES = ['cze', 'slo', 'eng', 'ger', 'fre', 'spa', 'ita', 'pol', 'hun', 'rus', 'ukr', 'jpn', 'kor', 'chi'];

/** ISO 639-2/B → BCP 47 for `Intl.DisplayNames`. */
const TO_BCP47: Record<string, string> = {
	cze: 'cs', slo: 'sk', eng: 'en', ger: 'de', fre: 'fr', spa: 'es', ita: 'it', pol: 'pl', hun: 'hu',
	rus: 'ru', ukr: 'uk', jpn: 'ja', kor: 'ko', chi: 'zh', dut: 'nl', swe: 'sv', por: 'pt', tur: 'tr'
};

/**
 * Names of the common languages for browsers without `Intl.DisplayNames` (Chromium < 81, i.e.
 * older TVs): per interface language, by BCP 47 code.
 */
const FALLBACK_NAMES: Record<string, Record<string, string>> = {
	cs: {
		cs: 'čeština', sk: 'slovenština', en: 'angličtina', de: 'němčina', fr: 'francouzština', es: 'španělština',
		it: 'italština', pl: 'polština', hu: 'maďarština', ru: 'ruština', uk: 'ukrajinština', ja: 'japonština',
		ko: 'korejština', zh: 'čínština', nl: 'nizozemština', sv: 'švédština', pt: 'portugalština', tr: 'turečtina'
	},
	sk: {
		cs: 'čeština', sk: 'slovenčina', en: 'angličtina', de: 'nemčina', fr: 'francúzština', es: 'španielčina',
		it: 'taliančina', pl: 'poľština', hu: 'maďarčina', ru: 'ruština', uk: 'ukrajinčina', ja: 'japončina',
		ko: 'kórejčina', zh: 'čínština', nl: 'holandčina', sv: 'švédčina', pt: 'portugalčina', tr: 'turečtina'
	},
	en: {
		cs: 'Czech', sk: 'Slovak', en: 'English', de: 'German', fr: 'French', es: 'Spanish', it: 'Italian',
		pl: 'Polish', hu: 'Hungarian', ru: 'Russian', uk: 'Ukrainian', ja: 'Japanese', ko: 'Korean',
		zh: 'Chinese', nl: 'Dutch', sv: 'Swedish', pt: 'Portuguese', tr: 'Turkish'
	}
};

/**
 * Name of an audio or subtitle track: always its language, the track title after it when it says
 * something more ("angličtina · full", "čeština · Režisérský komentář" in the Czech UI).
 */
export function trackName(track: { language?: string | null; title?: string | null }): string {
	const language = languageName(track.language);
	const title = track.title?.trim();
	if (!title || title.toLowerCase() === language.toLowerCase()) return language;
	return track.language ? `${language} · ${title}` : title;
}

/** Localized language name for an ISO 639-2 code ("cze" → "Czech"). */
export function languageName(code: string | null | undefined): string {
	if (!code) return t('common.unknown');
	const bcp = TO_BCP47[code] ?? code;
	const fallback = () => (FALLBACK_NAMES[i18n.locale] ?? FALLBACK_NAMES.en)[bcp] ?? code;
	if (typeof Intl.DisplayNames !== 'function') return fallback();
	try {
		return new Intl.DisplayNames([i18n.locale], { type: 'language' }).of(bcp) ?? fallback();
	} catch {
		return fallback();
	}
}
