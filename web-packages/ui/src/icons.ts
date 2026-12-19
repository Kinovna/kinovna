// Icon names for server-provided UI (plugin item actions), shared by the web and the TV.
// Separate entry `@kinovna/ui/icons`: the TV imports it without the Tailwind components.

import {
	Bookmark,
	BookmarkPlus,
	Captions,
	Check,
	Download,
	Flag,
	Heart,
	Languages,
	ListPlus,
	RefreshCw,
	Share2,
	Sparkles,
	Star
} from '@lucide/svelte';
import type { Component } from 'svelte';

/** Icon names extensions may use for item actions (`UiAction.icon`); unknown names fall back. */
const ICONS: Record<string, Component<{ size?: number }>> = {
	bookmark: Bookmark,
	'bookmark-plus': BookmarkPlus,
	captions: Captions,
	check: Check,
	download: Download,
	flag: Flag,
	heart: Heart,
	languages: Languages,
	'list-plus': ListPlus,
	refresh: RefreshCw,
	share: Share2,
	star: Star
};

export function actionIcon(name: string | null | undefined): Component<{ size?: number }> {
	return (name && ICONS[name]) || Sparkles;
}
