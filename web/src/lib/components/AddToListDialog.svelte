<script lang="ts">
	import { session } from '#lib/session.ts';
	import { PERMISSIONS, errorMessage, t, unwrap, type Schemas } from '@kinovna/core';
	import { Button, Dialog, Spinner, TextField, toast } from '@kinovna/ui';
	import { Plus } from '@lucide/svelte';
	import { SvelteSet } from 'svelte/reactivity';

	/** Adds an item to the user's custom lists or removes it (checkboxes), or to a new list. */
	let {
		itemId,
		memberOf,
		open = $bindable(false),
		onchange
	}: { itemId: string; memberOf: string[]; open?: boolean; onchange: () => void } = $props();

	let lists = $state.raw<Schemas['ListDto'][] | null>(null);
	let busy = $state<string | null>(null);
	let name = $state('');
	// svelte-ignore state_referenced_locally
	const selected = new SvelteSet(memberOf);

	// own lists plus others' lists the user may edit (shared for editing)
	let own = $derived((lists ?? []).filter((l) => l.can_edit && l.kind === 'custom'));

	function init(_node: HTMLElement) {
		void (async () => {
			try {
				lists = await unwrap(session.client.GET('/api/v1/me/lists'));
			} catch (e) {
				lists = [];
				toast.error(errorMessage(e));
			}
		})();
	}

	async function toggle(list: Schemas['ListDto']) {
		busy = list.id;
		const path = { params: { path: { id: list.id, item_id: itemId } } };
		try {
			if (selected.has(list.id)) {
				await unwrap(session.client.DELETE('/api/v1/lists/{id}/items/{item_id}', path));
				selected.delete(list.id);
			} else {
				await unwrap(session.client.PUT('/api/v1/lists/{id}/items/{item_id}', path));
				selected.add(list.id);
			}
			onchange();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busy = null;
		}
	}

	async function create(event: SubmitEvent) {
		event.preventDefault();
		if (!name.trim()) return;
		busy = 'new';
		try {
			const list = await unwrap(session.client.POST('/api/v1/me/lists', { body: { name } }));
			await unwrap(session.client.PUT('/api/v1/lists/{id}/items/{item_id}', { params: { path: { id: list.id, item_id: itemId } } }));
			lists = [...(lists ?? []), { ...list, item_count: 1 }];
			selected.add(list.id);
			name = '';
			onchange();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busy = null;
		}
	}
</script>

<Dialog bind:open title={t('lists.addTo')} size="sm">
	<div class="flex flex-col gap-4" {@attach init}>
		{#if lists === null}
			<div class="flex justify-center py-6 text-accent"><Spinner /></div>
		{:else}
			{#if own.length === 0}
				<p class="text-sm text-muted">{t('lists.noCustom')}</p>
			{:else}
				<ul class="flex flex-col gap-1">
					{#each own as list (list.id)}
						<li>
							<label class="flex cursor-pointer items-center gap-3 rounded-lg px-2 py-2 text-sm hover:bg-surface-2">
								<input
									type="checkbox"
									class="size-4 accent-[var(--color-accent)]"
									checked={selected.has(list.id)}
									disabled={busy !== null}
									onchange={() => toggle(list)}
								/>
								<span class="flex-1 truncate text-text">{list.name}</span>
								{#if !list.own}<span class="text-xs text-faint">{t('lists.by', { owner: list.owner })}</span>{/if}
								{#if busy === list.id}<Spinner size={14} />{/if}
							</label>
						</li>
					{/each}
				</ul>
			{/if}
			{#if session.can(PERMISSIONS.listsCreate)}
			<form class="flex items-end gap-2 border-t border-line pt-4" onsubmit={create}>
				<div class="flex-1"><TextField label={t('lists.newList')} bind:value={name} maxlength={200} /></div>
				<Button type="submit" loading={busy === 'new'} disabled={!name.trim()}>
					{#snippet icon()}<Plus size={16} />{/snippet}
					{t('lists.create')}
				</Button>
			</form>
			{/if}
		{/if}
	</div>
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (open = false)}>{t('common.close')}</Button>
	{/snippet}
</Dialog>
