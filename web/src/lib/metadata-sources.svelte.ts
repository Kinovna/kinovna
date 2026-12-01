// Metadata sources (TMDB and sources from plugins, e.g. IMDb) for searching and matching titles.

import { session } from '#lib/session.ts';
import { unwrap, type Schemas } from '@kinovna/core';

export type Candidate = Schemas['TmdbCandidate'];
export type MetadataSource = Schemas['MetadataSourceDto'];

class MetadataSources {
	list = $state.raw<MetadataSource[]>([{ id: 'tmdb', name: 'TMDB' }]);
	#loading: Promise<void> | null = null;

	/** Loads the sources once (without a plugin just TMDB). */
	load(): Promise<void> {
		this.#loading ??= unwrap(session.client.GET('/api/v1/admin/metadata/sources'))
			.then((list) => {
				if (list.length > 0) this.list = list;
			})
			.catch(() => {
				this.#loading = null;
			});
		return this.#loading;
	}
}

export const metadataSources = new MetadataSources();

/** Unique candidate key (source and ID at it). */
export function candidateKey(c: Candidate): string {
	return `${c.provider || 'tmdb'}:${c.external_id || c.tmdb_id}`;
}

/** Body for creating or re-matching a title from a candidate. */
export function sourceBody(c: Candidate): { tmdb_id?: number; provider?: string; external_id?: string } {
	return c.provider && c.provider !== 'tmdb' ? { provider: c.provider, external_id: c.external_id } : { tmdb_id: c.tmdb_id };
}
