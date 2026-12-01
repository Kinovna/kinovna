<script lang="ts">
	import HomeBlock from '#lib/components/HomeBlock.svelte';
	import { knownBlocks } from '#lib/home.ts';
	import { liveReload } from '#lib/live.svelte.ts';
	import { session } from '#lib/session.ts';
	import { PERMISSIONS, t } from '@kinovna/core';
	import { Button, EmptyState } from '@kinovna/ui';
	import { Clapperboard } from '@lucide/svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();

	liveReload(['item_added', 'item_updated', 'item_removed', 'item_watched', 'item_unwatched'], 'kinovna:home');

	let blocks = $derived(knownBlocks(data.home.blocks));
</script>

<svelte:head><title>{t('nav.home')} · {session.serverName}</title></svelte:head>

{#each blocks as block (block.id)}
	<HomeBlock {block} items={data.home.items} />
{:else}
	<EmptyState title={t('home.emptyTitle')} message={t('home.emptyHint')}>
		{#snippet icon()}<Clapperboard size={40} />{/snippet}
		{#if session.can(PERMISSIONS.libraryAdd)}<Button variant="primary" href="/admin/add">{t('nav.add')}</Button>{/if}
	</EmptyState>
{/each}
