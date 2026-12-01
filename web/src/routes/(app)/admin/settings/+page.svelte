<script lang="ts">
	import SettingsGroupCard from '#lib/components/SettingsGroupCard.svelte';
	import { session } from '#lib/session.ts';
	import { errorMessage, formatDateTime, t, unwrap, type Schemas } from '@kinovna/core';
	import { Badge, Button, Card, PageHeader, Spinner, confirm, toast } from '@kinovna/ui';
	import { KeyRound } from '@lucide/svelte';

	type Group = Schemas['SettingsGroup'];

	let groups = $state.raw<Group[] | null>(null);
	let audit = $state.raw<Schemas['AuditEntry'][]>([]);

	/** Server settings only: schedules live on Scheduled tasks, plugins and catalogs on Plugins. */
	const serverGroup = (id: string) => id !== 'tasks' && id !== 'plugins' && !id.startsWith('plugin.');

	function apply(response: Schemas['SettingsResponse']) {
		groups = response.groups.filter((g) => serverGroup(g.id));
	}

	async function load() {
		try {
			apply(await unwrap(session.client.GET('/api/v1/admin/settings')));
			audit = (await unwrap(session.client.GET('/api/v1/admin/settings/audit', { params: { query: { limit: 20 } } }))).items;
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}
	load();

	async function save(values: Record<string, unknown>) {
		apply(await unwrap(session.client.PUT('/api/v1/admin/settings', { body: { values, reset: [] } })));
		audit = (await unwrap(session.client.GET('/api/v1/admin/settings/audit', { params: { query: { limit: 20 } } }))).items;
	}

	function test(group: Group, values: Record<string, unknown>) {
		return unwrap(
			session.client.POST('/api/v1/admin/settings/test/{group}', { params: { path: { group: group.id } }, body: { values, reset: [] } })
		);
	}

	async function rotate(secret: 'jwt' | 'hmac' | 'aes') {
		const ok = await confirm({ title: t(`settings.rotate.${secret}`), message: t('settings.rotate.confirm'), danger: true });
		if (!ok) return;
		try {
			await unwrap(session.client.POST('/api/v1/admin/settings/rotate/{secret}', { params: { path: { secret } } }));
			toast.success(t('settings.rotate.done'));
			// rotating the JWT key signs this device out as well
			if (secret === 'jwt') location.reload();
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}
</script>

<svelte:head><title>{t('settings.title')} · {session.serverName}</title></svelte:head>

<PageHeader title={t('settings.title')} description={t('settings.description')} />

{#if groups === null}
	<div class="flex justify-center py-24 text-accent"><Spinner size={32} /></div>
{:else}
	<div class="grid gap-6 xl:grid-cols-2">
		{#each groups as group (group.id)}
			<SettingsGroupCard {group} onsave={save} ontest={(values) => test(group, values)}>
				{#snippet badges()}
					{#if group.customized.length > 0}<Badge tone="accent">{t('settings.customized')}</Badge>{/if}
				{/snippet}
			</SettingsGroupCard>
		{/each}

		<Card title={t('settings.rotate.title')} description={t('settings.rotate.description')}>
			<div class="flex flex-col gap-4">
				{#each ['jwt', 'hmac', 'aes'] as const as secret (secret)}
					<div class="flex items-center gap-4">
						<KeyRound size={20} class="shrink-0 text-accent" />
						<p class="flex-1 text-sm text-muted">{t(`settings.rotate.${secret}Hint`)}</p>
						<Button size="sm" variant="danger" onclick={() => rotate(secret)}>{t(`settings.rotate.${secret}`)}</Button>
					</div>
				{/each}
			</div>
		</Card>

		<Card title={t('settings.audit')}>
			{#if audit.length === 0}
				<p class="text-sm text-muted">{t('settings.auditEmpty')}</p>
			{:else}
				<ul class="flex flex-col divide-y divide-line">
					{#each audit as entry (entry.id)}
						<li class="py-2.5 text-sm">
							<p class="font-mono text-xs text-accent">{entry.key}</p>
							<p class="text-muted">
								{#if entry.secret}{t('settings.secretChanged')}{:else}{JSON.stringify(entry.old_value)} → {JSON.stringify(entry.new_value)}{/if}
							</p>
							<p class="text-xs text-faint">
								{formatDateTime(entry.changed_at)}
								{#if entry.changed_by_name}· {t('settings.changedBy', { user: entry.changed_by_name })}{/if}
							</p>
						</li>
					{/each}
				</ul>
			{/if}
		</Card>
	</div>
{/if}
