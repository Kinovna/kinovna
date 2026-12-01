<script lang="ts">
	import { AccountLink } from '#lib/account-link.svelte.ts';
	import AccountLinkDialog from '#lib/components/AccountLinkDialog.svelte';
	import SettingsGroupCard from '#lib/components/SettingsGroupCard.svelte';
	import { session } from '#lib/session.ts';
	import { errorMessage, t, unwrap, type Schemas } from '@kinovna/core';
	import { Badge, Button, EmptyState, PageHeader, Spinner, confirm, toast } from '@kinovna/ui';
	import { LogIn, Plug, Unplug } from '@lucide/svelte';

	type Group = Schemas['SettingsGroup'];

	/** Plugins with settings of the signed-in user (own accounts, e.g. a tracking service). */
	let groups = $state.raw<Group[] | null>(null);
	/** Services signed in with a code (account link), by group. */
	let links = $state.raw<Record<string, AccountLink>>({});
	let linking = $state<Group | null>(null);

	async function load() {
		try {
			const loaded = await unwrap(session.client.GET('/api/v1/me/integrations'));
			const next: Record<string, AccountLink> = {};
			for (const g of loaded.filter((g) => g.account_link)) {
				next[g.id] = links[g.id] ?? new AccountLink(g.id);
			}
			await Promise.all(Object.values(next).map((l) => l.load().catch((e) => toast.error(errorMessage(e)))));
			links = next;
			groups = loaded;
		} catch (e) {
			groups = [];
			toast.error(errorMessage(e));
		}
	}
	load();

	const connected = (group: Group) => links[group.id]?.connected ?? Object.values(group.secrets).some(Boolean);

	async function save(group: Group, values: Record<string, unknown>) {
		groups = await unwrap(
			session.client.PUT('/api/v1/me/integrations/{group}', { params: { path: { group: group.id } }, body: { values, reset: [] } })
		);
	}

	function test(group: Group, values: Record<string, unknown>) {
		return unwrap(
			session.client.POST('/api/v1/me/integrations/{group}/test', { params: { path: { group: group.id } }, body: { values, reset: [] } })
		);
	}

	async function disconnect(group: Group) {
		const ok = await confirm({
			title: t('profile.disconnect'),
			message: t('profile.disconnectConfirm', { service: group.title }),
			confirmLabel: t('profile.disconnect'),
			danger: true
		});
		if (!ok) return;
		try {
			await unwrap(session.client.DELETE('/api/v1/me/integrations/{group}', { params: { path: { group: group.id } } }));
			await load();
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}
</script>

<svelte:head><title>{t('myPlugins.title')} · {session.serverName}</title></svelte:head>

<PageHeader title={t('myPlugins.title')} description={t('myPlugins.description')} />

{#if groups === null}
	<div class="flex justify-center py-24 text-accent"><Spinner size={32} /></div>
{:else if groups.length === 0}
	<EmptyState title={t('myPlugins.empty')} message={t('myPlugins.emptyHint')}>
		{#snippet icon()}<Plug size={40} />{/snippet}
	</EmptyState>
{:else}
	<div class="grid gap-6 xl:grid-cols-2">
		{#each groups as group (group.id)}
			<SettingsGroupCard {group} onsave={(values) => save(group, values)} ontest={(values) => test(group, values)}>
				{#snippet badges()}
					{#if connected(group)}
						<Badge tone="success">
							{links[group.id]?.status?.account
								? t('myPlugins.connectedAs', { account: links[group.id].status?.account ?? '' })
								: t('profile.connected')}
						</Badge>
					{/if}
				{/snippet}
				{#snippet actions()}
					{#if group.account_link && !connected(group)}
						<Button variant="primary" onclick={() => (linking = group)}>
							{#snippet icon()}<LogIn size={16} />{/snippet}
							{t('myPlugins.connectAccount')}
						</Button>
					{/if}
					{#if connected(group)}
						<Button variant="ghost" onclick={() => disconnect(group)}>
							{#snippet icon()}<Unplug size={16} />{/snippet}
							{t('profile.disconnect')}
						</Button>
					{/if}
				{/snippet}
			</SettingsGroupCard>
		{/each}
	</div>
{/if}

{#if linking && links[linking.id]}
	<AccountLinkDialog
		link={links[linking.id]}
		service={linking.title}
		bind:open={() => linking !== null, (v) => !v && (linking = null)}
		onconnected={load}
	/>
{/if}
