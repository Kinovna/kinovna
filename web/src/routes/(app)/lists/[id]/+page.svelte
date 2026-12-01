<script lang="ts">
	import { POSTER_GRID } from '#lib/items.ts';
	import ItemPoster from '#lib/components/ItemPoster.svelte';
	import ListBadges from '#lib/components/ListBadges.svelte';
	import ListEditDialog from '#lib/components/ListEditDialog.svelte';
	import ShareListDialog from '#lib/components/ShareListDialog.svelte';
	import { liveReload } from '#lib/live.svelte.ts';
	import { listIcon, listName } from '#lib/lists.ts';
	import { session } from '#lib/session.ts';
	import { PERMISSIONS, errorMessage, t, unwrap } from '@kinovna/core';
	import { Button, EmptyState, PageHeader, confirm, toast } from '@kinovna/ui';
	import { ArrowLeft, ArrowRight, Pencil, Share2, Trash2, X } from '@lucide/svelte';
	import { goto, invalidate } from '$app/navigation';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();

	let list = $derived(data.detail.list);
	let items = $derived(data.detail.items);
	let editable = $derived(list.can_edit);
	let manageable = $derived(list.own && list.kind === 'custom');
	let editOpen = $state(false);
	let shareOpen = $state(false);
	let busy = $state<string | null>(null);

	const reload = () => invalidate(`kinovna:list:${list.id}`);
	liveReload(['list_updated', 'list_item_added', 'list_item_removed'], reload, (e) => e.list_id === list.id);

	async function remove(itemId: string) {
		busy = itemId;
		try {
			await unwrap(session.client.DELETE('/api/v1/lists/{id}/items/{item_id}', { params: { path: { id: list.id, item_id: itemId } } }));
			await reload();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busy = null;
		}
	}

	async function move(index: number, by: number) {
		const order = items.map((i) => i.id);
		const [moved] = order.splice(index, 1);
		order.splice(index + by, 0, moved);
		busy = moved;
		try {
			await unwrap(session.client.PUT('/api/v1/lists/{id}/order', { params: { path: { id: list.id } }, body: { items: order } }));
			await reload();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busy = null;
		}
	}

	async function deleteList() {
		const ok = await confirm({
			title: t('lists.delete'),
			message: t('lists.deleteConfirm', { name: list.name }),
			confirmLabel: t('lists.delete'),
			danger: true
		});
		if (!ok) return;
		try {
			await unwrap(session.client.DELETE('/api/v1/lists/{id}', { params: { path: { id: list.id } } }));
			await goto('/lists', { invalidateAll: true });
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}
</script>

<svelte:head><title>{listName(list)} · {session.serverName}</title></svelte:head>

<a href="/lists" class="mb-4 inline-flex items-center gap-1 text-sm text-muted hover:text-text">
	<ArrowLeft size={14} />{t('lists.title')}
</a>

<PageHeader title={listName(list)} description={list.description || undefined}>
	{#snippet actions()}
		<ListBadges {list} />
		{#if !list.own}<span class="text-sm text-muted">{t('lists.by', { owner: list.owner })}</span>{/if}
		{#if manageable}
			{#if session.can(PERMISSIONS.listsShare)}
				<Button variant="ghost" onclick={() => (shareOpen = true)}>
					{#snippet icon()}<Share2 size={16} />{/snippet}
					{t('lists.share')}
				</Button>
			{/if}
			<Button variant="ghost" onclick={() => (editOpen = true)}>
				{#snippet icon()}<Pencil size={16} />{/snippet}
				{t('lists.edit')}
			</Button>
			<Button variant="ghost" onclick={deleteList}>
				{#snippet icon()}<Trash2 size={16} />{/snippet}
				{t('lists.delete')}
			</Button>
		{/if}
	{/snippet}
</PageHeader>

{#if items.length === 0}
	{@const Icon = listIcon(list)}
	<EmptyState title={t('lists.empty')} message={t('lists.emptyHint')}>
		{#snippet icon()}<Icon size={40} />{/snippet}
	</EmptyState>
{:else}
	<div class={POSTER_GRID}>
		{#each items as item, i (item.id)}
			<div class="group relative">
				<ItemPoster {item} />
				{#if editable}
					<div class="absolute top-1.5 right-1.5 flex gap-1 opacity-0 transition-opacity group-hover:opacity-100 focus-within:opacity-100">
						{#if list.kind === 'custom'}
							<button
								class="rounded-full bg-black/70 p-1.5 text-text hover:bg-black disabled:opacity-30"
								aria-label={t('lists.moveLeft')}
								disabled={i === 0 || busy !== null}
								onclick={() => move(i, -1)}
							>
								<ArrowLeft size={14} />
							</button>
							<button
								class="rounded-full bg-black/70 p-1.5 text-text hover:bg-black disabled:opacity-30"
								aria-label={t('lists.moveRight')}
								disabled={i === items.length - 1 || busy !== null}
								onclick={() => move(i, 1)}
							>
								<ArrowRight size={14} />
							</button>
						{/if}
						<button
							class="rounded-full bg-black/70 p-1.5 text-text hover:bg-danger disabled:opacity-30"
							aria-label={t('lists.removeItem')}
							disabled={busy !== null}
							onclick={() => remove(item.id)}
						>
							<X size={14} />
						</button>
					</div>
				{/if}
			</div>
		{/each}
	</div>
{/if}

{#if shareOpen}
	<ShareListDialog {list} bind:open={shareOpen} onsaved={() => reload()} />
{/if}

{#if editOpen}
	<ListEditDialog {list} bind:open={editOpen} onsaved={() => reload()} />
{/if}
