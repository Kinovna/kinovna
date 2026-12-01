// The user's look of text subtitles (`/me/subtitle-style`), the same in every app. Changes apply
// at once (`apply`, e.g. the player's appearance) and are saved shortly after the last one.

import { unwrap, type Schemas } from '@kinovna/api-client';
import type { Session } from './session.svelte';

/** Every field present (the API may leave out defaults). */
export type SubtitleStyleSetting = Required<Schemas['SubtitleStyle']>;

export const DEFAULT_SUBTITLE_LOOK: SubtitleStyleSetting = {
	scale: 1,
	color: '#ffffff',
	edge: 'outline',
	position: 100,
	bold: false
};

const SAVE_DELAY_MS = 600;

export class SubtitleStyleStore {
	style = $state<SubtitleStyleSetting>(DEFAULT_SUBTITLE_LOOK);
	changed = $derived(JSON.stringify(this.style) !== JSON.stringify(DEFAULT_SUBTITLE_LOOK));
	#session: Session;
	#apply: (style: SubtitleStyleSetting) => void;
	#onerror: (error: unknown) => void;
	#timer: ReturnType<typeof setTimeout> | undefined;

	constructor(
		session: Session,
		options: { apply: (style: SubtitleStyleSetting) => void; onerror?: (error: unknown) => void }
	) {
		this.#session = session;
		this.#apply = options.apply;
		this.#onerror = options.onerror ?? ((e) => console.warn('subtitle style', e));
	}

	/** Loads the user's style (after sign-in); a failure keeps the current one. */
	async load() {
		if (!this.#session.user) return;
		try {
			this.#set({ ...DEFAULT_SUBTITLE_LOOK, ...(await unwrap(this.#session.client.GET('/api/v1/me/subtitle-style'))) });
		} catch (e) {
			this.#onerror(e);
		}
	}

	update(change: Partial<SubtitleStyleSetting>) {
		this.#set({ ...this.style, ...change });
		clearTimeout(this.#timer);
		this.#timer = setTimeout(() => void this.#save(), SAVE_DELAY_MS);
	}

	reset() {
		this.update(DEFAULT_SUBTITLE_LOOK);
	}

	#set(style: SubtitleStyleSetting) {
		this.style = style;
		this.#apply(style);
	}

	async #save() {
		try {
			await unwrap(this.#session.client.PUT('/api/v1/me/subtitle-style', { body: this.style }));
		} catch (e) {
			this.#onerror(e);
		}
	}
}
