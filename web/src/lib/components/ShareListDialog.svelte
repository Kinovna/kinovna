<script lang="ts">
	import { session } from '#lib/session.ts';
	import { errorMessage, t, unwrap, type Schemas } from '@kinovna/core';
	import { Button, Dialog, SelectField, Spinner, toast } from '@kinovna/ui';
	import { UserRound, Users } from '@lucide/svelte';
	import type { Component } from 'svelte';
	import { SvelteMap } from 'svelte/reactivity';

	/** Shares a custom list with all users and/or chosen users, each view-only or allowed to edit items. */
	let {
		list,
		open = $bindable(false),
		onsaved
	}: { list: Schemas['ListDto']; open?: boolean; onsaved: () => void } = $props();

	type Level = 'none' | 'view' | 'edit';

	const toVisibility: Record<Level, string> = { none: 'private', view: 'shared', edit: 'shared_edit' };

	let users = $state.raw<Schemas['UserRefDto'][] | null>(null);
	let busy = $state(false);
	// svelte-ignore state_referenced_locally
	let everyone = $state<Level>(list.visibility === 'shared_edit' ? 'edit' : list.visibility === 'shared' ? 'view' : 'none');
	const levels = new SvelteMap<string, Level>();

	const options = $derived([
		{ value: 'none', label: t('lists.accessNone') },
		{ value: 'view', label: t('lists.accessView') },
		{ value: 'edit', label: t('lists.accessEdit') }
	]);

	function init(_node: HTMLElement) {
		void (async () => {
			try {
				const path = { params: { path: { id: list.id } } };
				const [all, shares] = await Promise.all([
					unwrap(session.client.GET('/api/v1/users')),
					unwrap(session.client.GET('/api/v1/lists/{id}/shares', path))
				]);
				for (const s of shares) levels.set(s.user_id, s.can_edit ? 'edit' : 'view');
				users = all;
			} catch (e) {
				users = [];
				toast.error(errorMessage(e));
			}
		})();
	}

	async function save() {
		busy = true;
		const shares = [...levels]
			.filter(([, level]) => level !== 'none')
			.map(([user_id, level]) => ({ user_id, can_edit: level === 'edit' }));
		try {
			await unwrap(
				session.client.PUT('/api/v1/lists/{id}/shares', {
					params: { path: { id: list.id } },
					body: { shares, everyone: toVisibility[everyone] }
				})
			);
			toast.success(t('lists.sharesSaved'));
			open = false;
			onsaved();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busy = false;
		}
	}
</script>

{#snippet row(Icon: Component<{ size?: number }>, label: string, value: Level, set: (v: Level) => void)}
	<div class="flex items-center gap-3">
		<div class="flex size-9 shrink-0 items-center justify-center rounded-full bg-surface-2 text-muted"><Icon size={18} /></div>
		<span class="flex-1 truncate text-sm text-text">{label}</span>
		<div class="w-44">
			<SelectField aria-label={label} {options} bind:value={() => value, (v) => set(v as Level)} />
		</div>
	</div>
{/snippet}

<Dialog bind:open title={t('lists.shareTitle')} size="sm">
	<div class="flex flex-col gap-4" {@attach init}>
		<p class="text-sm text-muted">{t('lists.shareIntro')}</p>
		{@render row(Users, t('lists.everyone'), everyone, (v) => (everyone = v))}
		<div class="border-t border-line pt-4">
			<h3 class="mb-3 text-xs font-semibold tracking-wider text-faint uppercase">{t('lists.people')}</h3>
			{#if users === null}
				<div class="flex justify-center py-6 text-accent"><Spinner /></div>
			{:else if users.length === 0}
				<p class="text-sm text-muted">{t('lists.noUsers')}</p>
			{:else}
				<ul class="flex flex-col gap-2">
					{#each users as user (user.id)}
						<li>{@render row(UserRound, user.username, levels.get(user.id) ?? 'none', (v) => levels.set(user.id, v))}</li>
					{/each}
				</ul>
			{/if}
		</div>
	</div>
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (open = false)}>{t('common.cancel')}</Button>
		<Button variant="primary" loading={busy} disabled={users === null} onclick={save}>{t('common.save')}</Button>
	{/snippet}
</Dialog>
