import { i18n, t, type Schemas } from '@kinovna/core';

/** Built-in roles have translated names; custom roles keep the name the administrator gave them. */
export function roleLabel(role: { key: string; name: string }): string {
	const key = `roles.builtin.${role.key}`;
	return i18n.has(key) ? t(key) : role.name;
}

/** Translated title of a core permission; plugin permissions bring their own title. */
export function permissionTitle(p: { key: string; title?: string | null }): string {
	const key = `perm.${p.key}.title`;
	return p.title ?? (i18n.has(key) ? t(key) : p.key);
}

export function permissionDescription(p: { key: string; description?: string | null }): string {
	const key = `perm.${p.key}.description`;
	return p.description ?? (i18n.has(key) ? t(key) : '');
}

/** Pattern granting every plugin, including ones installed later. */
export const ALL_PLUGINS = 'plugin.*.use';

/** What a role may see from the library. */
export interface RoleContent {
	/** `null` = the whole library. */
	library_access: Schemas['LocationDto'][] | null;
	max_age: number | null;
	allow_unrated: boolean;
}

/** Content restrictions of a role (folders or an age limit). */
export function isRestricted(role: { library_access?: unknown; max_age?: number | null }): boolean {
	return role.library_access != null || role.max_age != null;
}

/** Age steps offered for limits and ratings. */
export const AGE_STEPS = [0, 6, 12, 15, 18] as const;

/** Select options for an age (`''` = none) with the given label for no value. */
export function ageOptions(none: string): { value: string; label: string }[] {
	return [
		{ value: '', label: none },
		...AGE_STEPS.map((a) => ({ value: String(a), label: a === 0 ? t('roles.content.ageAll') : t('item.ageBadge', { age: a }) }))
	];
}
