<script lang="ts">
	import ListBadges from '#lib/components/ListBadges.svelte';
	import ListEditDialog from '#lib/components/ListEditDialog.svelte';
	import { liveReload } from '#lib/live.svelte.ts';
	import { listIcon, listName } from '#lib/lists.ts';
	import { session } from '#lib/session.ts';
	import { PERMISSIONS, t, type Schemas } from '@kinovna/core';
	import { Button, PageHeader } from '@kinovna/ui';
	import { Plus, Users } from '@lucide/svelte';
	import { goto } from '$app/navigation';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();

	let createOpen = $state(false);
	let own = $derived(data.lists.filter((l) => l.own));
	let shared = $derived(data.lists.filter((l) => !l.own));

	liveReload(['list_created', 'list_updated', 'list_deleted', 'list_item_added', 'list_item_removed'], 'kinovna:lists');
</script>

<svelte:head><title>{t('lists.title')} · {session.serverName}</title></svelte:head>

<PageHeader title={t('lists.title')} description={t('lists.intro')}>
	{#snippet actions()}
		{#if session.can(PERMISSIONS.listsCreate)}
			<Button variant="primary" onclick={() => (createOpen = true)}>
				{#snippet icon()}<Plus size={16} />{/snippet}
				{t('lists.newList')}
			</Button>
		{/if}
	{/snippet}
</PageHeader>

{#snippet card(list: Schemas['ListDto'])}
	{@const Icon = listIcon(list)}
	<a
		href="/lists/{list.id}"
		class="flex items-center gap-4 rounded-2xl border border-line bg-surface p-4 transition-colors hover:border-accent"
	>
		<div class="flex size-11 shrink-0 items-center justify-center rounded-xl bg-surface-2 text-accent"><Icon size={22} /></div>
		<div class="min-w-0 flex-1">
			<p class="truncate font-semibold text-text">{listName(list)}</p>
			<p class="text-sm text-muted">
				{t('lists.count', { count: list.item_count })}
				{#if !list.own}· {t('lists.by', { owner: list.owner })}{/if}
			</p>
		</div>
		<div class="flex flex-wrap justify-end gap-1">
			<ListBadges {list} />
		</div>
	</a>
{/snippet}

<div class="grid gap-3 md:grid-cols-2 xl:grid-cols-3">
	{#each own as list (list.id)}{@render card(list)}{/each}
</div>

{#if shared.length > 0}
	<h2 class="mt-10 mb-3 flex items-center gap-2 text-xs font-semibold tracking-wider text-faint uppercase">
		<Users size={14} />{t('lists.sharedWithMe')}
	</h2>
	<div class="grid gap-3 md:grid-cols-2 xl:grid-cols-3">
		{#each shared as list (list.id)}{@render card(list)}{/each}
	</div>
{/if}

{#if createOpen}
	<ListEditDialog bind:open={createOpen} onsaved={(list) => goto(`/lists/${list.id}`)} />
{/if}
