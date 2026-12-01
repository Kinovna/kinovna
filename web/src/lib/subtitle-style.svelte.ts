import { session } from '#lib/session.ts';
import { SubtitleStyleStore, errorMessage } from '@kinovna/core';
import { setSubtitleAppearance } from '@kinovna/player';
import { toast } from '@kinovna/ui';

/** User's subtitle style: the player applies it immediately, it is saved to the server after a moment. */
export const subtitleStyle = new SubtitleStyleStore(session, {
	apply: setSubtitleAppearance,
	onerror: (e) => toast.error(errorMessage(e))
});

let loaded: string | null = null;

/** Loads the style once for the signed-in user. */
export function ensureSubtitleStyle() {
	const user = session.user?.id ?? null;
	if (!user || loaded === user) return;
	loaded = user;
	void subtitleStyle.load();
}
