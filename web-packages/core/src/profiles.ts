// Profiles of an account and the parental lock, shared by the web-based clients.

import { ApiError, unwrap, type KinovnaClient, type Schemas } from '@kinovna/api-client';

export type Profile = Schemas['ProfileDto'];
export type Profiles = Schemas['ProfilesDto'];
export type Restriction = Schemas['RestrictionDto'];

/** Age limits offered for a restricted profile. */
export const AGE_LIMITS = [0, 6, 12, 15, 18] as const;

/** Avatar colours offered for a profile. */
export const PROFILE_COLORS = ['#e8a33d', '#e5484d', '#30a46c', '#0090ff', '#8e4ec6', '#d6409f', '#12a594', '#6e6e7a'] as const;

/** Avatar colour of a profile (its own, otherwise one derived from the id). */
export function profileColor(profile: { id: string; avatar_color?: string | null }): string {
	if (profile.avatar_color) return profile.avatar_color;
	let hash = 0;
	for (const ch of profile.id) hash = (hash * 31 + ch.charCodeAt(0)) >>> 0;
	return PROFILE_COLORS[hash % PROFILE_COLORS.length];
}

/** Profiles of the signed-in user's account. */
export function loadProfiles(client: KinovnaClient): Promise<Profiles> {
	return unwrap(client.GET('/api/v1/profiles'));
}

/** The request failed because the title is locked in this profile. */
export function isPinRequired(error: unknown): boolean {
	return error instanceof ApiError && error.code === 'pin_required';
}

/** Playback failed because the user's access (subscription) expired. */
export function isAccessExpired(error: unknown): boolean {
	return error instanceof ApiError && error.code === 'access_expired';
}

/** Result of unlocking a title with the account PIN. */
export type UnlockResult = 'ok' | 'wrong' | 'noPin' | 'tooMany';

/** Unlocks a locked title (the whole movie or series) with the account PIN. */
export async function unlockTitle(client: KinovnaClient, itemId: string, pin: string): Promise<UnlockResult> {
	try {
		await unwrap(client.POST('/api/v1/profiles/unlock', { body: { item_id: itemId, pin } }));
		return 'ok';
	} catch (error) {
		if (error instanceof ApiError) {
			if (error.status === 422) return 'wrong';
			if (error.status === 409) return 'noPin';
			if (error.status === 503) return 'tooMany';
		}
		throw error;
	}
}
