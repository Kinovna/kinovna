/** Display names of known metadata and tracking providers; unknown ids are shown as they are. */
const NAMES: Record<string, string> = {
	tmdb: 'TMDB',
	imdb: 'IMDb',
	tvdb: 'TVDB',
	trakt: 'Trakt',
	histra: 'Histra',
	csfd: 'ČSFD',
	simkl: 'Simkl',
	anidb: 'AniDB'
};

export function providerName(provider: string): string {
	return NAMES[provider] ?? provider;
}

/** Providers offered when adding an id (any other name can be typed). */
export const KNOWN_PROVIDERS = ['imdb', 'tvdb', 'trakt', 'histra', 'csfd', 'simkl', 'anidb'];
