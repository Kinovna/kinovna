// Minimal runes-based i18n. All user-facing strings go through `t()`.
// Locales are plain nested dictionaries; English is the base and the fallback.

import { ApiError } from '@kinovna/api-client';
import { cs } from './locales/cs';
import { en } from './locales/en';
import { sk } from './locales/sk';

export type Dictionary = { [key: string]: string | Dictionary };
export type Params = Record<string, string | number>;

function lookup(dict: Dictionary | undefined, key: string): string | Dictionary | undefined {
	let node: string | Dictionary | undefined = dict;
	for (const part of key.split('.')) {
		if (node === undefined || typeof node === 'string') return undefined;
		node = node[part];
	}
	return node;
}

function interpolate(text: string, params?: Params): string {
	if (!params) return text;
	return text.replace(/\{(\w+)\}/g, (_, name: string) => String(params[name] ?? `{${name}}`));
}

class I18n {
	locale = $state('en');
	#dictionaries: Record<string, Dictionary>;

	constructor(dictionaries: Record<string, Dictionary>) {
		this.#dictionaries = dictionaries;
	}

	get locales(): string[] {
		return Object.keys(this.#dictionaries);
	}

	register(locale: string, dictionary: Dictionary) {
		this.#dictionaries[locale] = dictionary;
	}

	/** Adds client-specific sections (e.g. `tv`) to a locale, keeping the shared ones. */
	extend(locale: string, sections: Dictionary) {
		this.#dictionaries[locale] = { ...this.#dictionaries[locale], ...sections };
	}

	has(key: string): boolean {
		return typeof lookup(this.#dictionaries[this.locale], key) === 'string' || typeof lookup(this.#dictionaries.en, key) === 'string';
	}

	/** Translates `key`. With `params.count` a `{ one, other }` entry picks the plural form. */
	t(key: string, params?: Params): string {
		const resolve = (locale: string) => {
			let entry = lookup(this.#dictionaries[locale], key);
			if (entry && typeof entry === 'object' && params?.count !== undefined) {
				const form = new Intl.PluralRules(locale).select(Number(params.count));
				entry = entry[form] ?? entry.other;
			}
			return typeof entry === 'string' ? entry : undefined;
		};
		const text = resolve(this.locale) ?? resolve('en') ?? key;
		return interpolate(text, params);
	}
}

export const i18n = new I18n({ en, cs, sk });

/** Interface languages offered to users (native names live under `languages.*`). */
export const LANGUAGES = ['en', 'cs', 'sk'] as const;
export type Language = (typeof LANGUAGES)[number];

/** Switches the interface language (unknown codes fall back to English). */
export function setLocale(code: string | null | undefined) {
	const locale = (LANGUAGES as readonly string[]).includes(code ?? '') ? (code as string) : 'en';
	i18n.locale = locale;
	if (typeof document !== 'undefined') document.documentElement.lang = locale;
}

/** Shorthand for `i18n.t`. Reactive: re-renders when `i18n.locale` changes. */
export function t(key: string, params?: Params): string {
	return i18n.t(key, params);
}

/** User-facing message for an error, translated by the server's machine `code` when known. */
/** Error codes whose server detail explains the cause better than a generic message. */
const DETAILED = new Set(['unavailable', 'conflict']);

export function errorMessage(error: unknown): string {
	if (error instanceof ApiError) {
		const key = `errors.${error.code}`;
		if (error.errors.length > 0) return error.errors.map((e) => e.message).join(', ');
		// for an unavailable service and a conflict the detail carries the specific cause (e.g. what to configure)
		if (error.detail && DETAILED.has(error.code)) return error.detail;
		if (i18n.has(key)) return t(key);
		// response from a proxy in front of the server (HTML instead of an API error)
		if (error.status === 413) return t('errors.too_large');
		return error.detail ?? t('errors.unknown');
	}
	if (error instanceof TypeError) return t('errors.network');
	return t('errors.unknown');
}
