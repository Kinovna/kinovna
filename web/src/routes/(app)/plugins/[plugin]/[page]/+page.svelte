<script lang="ts">
	import PluginFrame from '#lib/components/PluginFrame.svelte';
	import { pluginPages } from '#lib/plugin-pages.svelte.ts';
	import { session } from '#lib/session.ts';
	import { t } from '@kinovna/core';
	import { EmptyState, Spinner } from '@kinovna/ui';
	import { Puzzle } from '@lucide/svelte';
	import { page } from '$app/state';

	let loaded = $state(false);
	let current = $derived(pluginPages.find(page.params.plugin ?? '', page.params.page ?? ''));

	/** Fresh list (and UI address signature) on every page open. */
	function load(_node: HTMLElement) {
		pluginPages
			.refresh()
			.catch(() => {})
			.finally(() => (loaded = true));
	}
</script>

<svelte:head><title>{current?.title ?? t('plugins.page.title')} · {session.serverName}</title></svelte:head>

<div {@attach load}>
	{#if current}
		{#key `${current.plugin_id}/${current.id}${page.url.search}`}<PluginFrame page={current} query={page.url.search} />{/key}
	{:else if !loaded}
		<div class="flex justify-center py-20"><Spinner size={32} /></div>
	{:else}
		<EmptyState title={t('plugins.page.unavailable')} message={t('plugins.page.unavailableHint')}>
			{#snippet icon()}<Puzzle size={40} />{/snippet}
		</EmptyState>
	{/if}
</div>
