import type { Schemas } from '@kinovna/core';
import { Bookmark, Heart, ListVideo } from '@lucide/svelte';
import type { Component } from 'svelte';

export { listName } from '@kinovna/core';

export function listIcon(list: Pick<Schemas['ListDto'], 'kind'>): Component<{ size?: number; class?: string }> {
	if (list.kind === 'favorites') return Heart;
	if (list.kind === 'watchlist') return Bookmark;
	return ListVideo;
}
