<script lang="ts">
	import { session } from '#lib/session.ts';
	import { errorMessage, t, unwrap, type Schemas } from '@kinovna/core';
	import { Button, toast } from '@kinovna/ui';
	import { Bookmark, BookmarkCheck, Heart, ListPlus } from '@lucide/svelte';
	import { invalidateAll } from '$app/navigation';
	import AddToListDialog from './AddToListDialog.svelte';

	/** Favorite (heart), watchlist and custom lists of an item for the signed-in user. */
	let { itemId, userData }: { itemId: string; userData: Schemas['UserDataDto'] | null | undefined } = $props();

	let busy = $state<'favorite' | 'watchlist' | null>(null);
	let listsOpen = $state(false);

	let favorite = $derived(userData?.favorite ?? false);
	let watchlist = $derived(userData?.watchlist ?? false);
	let inLists = $derived(userData?.lists ?? []);

	async function toggle(kind: 'favorite' | 'watchlist', on: boolean) {
		busy = kind;
		const path = { params: { path: { id: itemId } } };
		try {
			if (kind === 'favorite') {
				await unwrap(on ? session.client.DELETE('/api/v1/items/{id}/favorite', path) : session.client.PUT('/api/v1/items/{id}/favorite', path));
			} else {
				await unwrap(on ? session.client.DELETE('/api/v1/items/{id}/watchlist', path) : session.client.PUT('/api/v1/items/{id}/watchlist', path));
			}
			await invalidateAll();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busy = null;
		}
	}
</script>

<Button
	variant="ghost"
	loading={busy === 'favorite'}
	onclick={() => toggle('favorite', favorite)}
	aria-pressed={favorite}
	title={favorite ? t('lists.unfavorite') : t('lists.favorite')}
>
	{#snippet icon()}<Heart size={16} class={favorite ? 'fill-danger text-danger' : ''} />{/snippet}
	{t('lists.favorites')}
</Button>
<Button variant={watchlist ? 'secondary' : 'ghost'} loading={busy === 'watchlist'} onclick={() => toggle('watchlist', watchlist)} aria-pressed={watchlist}>
	{#snippet icon()}{#if watchlist}<BookmarkCheck size={16} class="text-accent" />{:else}<Bookmark size={16} />{/if}{/snippet}
	{t('lists.watchlist')}
</Button>
<Button variant="ghost" onclick={() => (listsOpen = true)}>
	{#snippet icon()}<ListPlus size={16} />{/snippet}
	{inLists.length > 0 ? t('lists.inLists', { count: inLists.length }) : t('lists.addTo')}
</Button>

{#if listsOpen}
	<AddToListDialog {itemId} memberOf={inLists} bind:open={listsOpen} onchange={() => invalidateAll()} />
{/if}
