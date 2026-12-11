<script lang="ts">
	import { session } from '#lib/session.ts';
	import { errorMessage, t, unwrap } from '@kinovna/core';
	import { Button, confirm, toast } from '@kinovna/ui';
	import { Check, Eraser, Undo2 } from '@lucide/svelte';
	import { invalidateAll } from '$app/navigation';

	/**
	 * Marks a movie, episode, season or whole series as (un)watched. Started titles (in progress, or
	 * a series with some episodes watched) also get "Clear progress": positions and watched marks go.
	 * `scope="season"`: the selected season on a series page (labels name the season).
	 */
	let {
		itemId,
		watched,
		started = false,
		scope = 'item'
	}: { itemId: string; watched: boolean; started?: boolean; scope?: 'item' | 'season' } = $props();

	let season = $derived(scope === 'season');

	let busy = $state<'toggle' | 'reset' | null>(null);

	async function run(action: 'toggle' | 'reset', watch: boolean) {
		busy = action;
		try {
			const path = { params: { path: { id: itemId } } };
			if (watch) await unwrap(session.client.POST('/api/v1/items/{id}/watched', path));
			else await unwrap(session.client.DELETE('/api/v1/items/{id}/watched', path));
			// progress bars and unwatched counts come from the server
			await invalidateAll();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busy = null;
		}
	}

	async function reset() {
		const ok = await confirm({
			title: t('item.resetProgress'),
			message: t('item.resetProgressConfirm'),
			confirmLabel: t('item.resetProgress'),
			danger: true
		});
		if (ok) await run('reset', false);
	}
</script>

<Button variant={watched ? 'secondary' : 'ghost'} loading={busy === 'toggle'} onclick={() => run('toggle', !watched)}>
	{#snippet icon()}{#if watched}<Undo2 size={16} />{:else}<Check size={16} />{/if}{/snippet}
	{#if season}{watched ? t('item.markSeasonUnwatched') : t('item.markSeasonWatched')}{:else}{watched ? t('item.markUnwatched') : t('item.markWatched')}{/if}
</Button>
{#if started && !watched}
	<Button variant="ghost" loading={busy === 'reset'} onclick={reset}>
		{#snippet icon()}<Eraser size={16} />{/snippet}
		{season ? t('item.resetSeasonProgress') : t('item.resetProgress')}
	</Button>
{/if}
