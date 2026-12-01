<script lang="ts">
	import { session } from '#lib/session.ts';
	import { PERMISSIONS, errorMessage, formatDateTime, t, unwrap, type Schemas } from '@kinovna/core';
	import { Badge, Button, Dialog, Switch, toast } from '@kinovna/ui';
	import { CircleAlert, ExternalLink, Package, RefreshCw, RotateCw, Settings, Trash2 } from '@lucide/svelte';
	import ConvertCopiesDialog from './ConvertCopiesDialog.svelte';
	import PluginPermissions from './PluginPermissions.svelte';
	import SettingsGroupCard from './SettingsGroupCard.svelte';

	type Plugin = Schemas['PluginDto'];

	/** An installed plugin: state, enable/disable, restart, update and uninstall. */
	let {
		plugin,
		updateVersion = null,
		settings = null,
		onsavesettings,
		onchange
	}: {
		plugin: Plugin;
		updateVersion?: string | null;
		/** Server-wide settings of the plugin (`plugin.<id>.*`), edited here instead of Settings. */
		settings?: Schemas['SettingsGroup'] | null;
		onsavesettings: (values: Record<string, unknown>) => Promise<void>;
		onchange: () => void;
	} = $props();

	let settingsOpen = $state(false);

	let busy = $state<'toggle' | 'auto' | 'restart' | 'update' | 'uninstall' | null>(null);
	let uninstallOpen = $state(false);
	let purge = $state(false);

	let caps = $derived(plugin.capabilities as Record<string, unknown> | null);
	let provides = $derived(
		caps
			? [
					(caps.events as unknown[] | undefined)?.length ? t('plugins.cap.events') : null,
					caps.home_blocks != null ? t('plugins.cap.home') : null,
					caps.item_actions ? t('plugins.cap.actions') : null,
					(caps.tasks as unknown[] | undefined)?.length ? t('plugins.cap.tasks') : null,
					caps.subtitles ? t('plugins.cap.subtitles') : null
				].filter((c): c is string => c !== null)
			: []
	);
	let status = $derived(
		plugin.last_error && plugin.enabled ? 'failed' : !plugin.enabled ? 'disabled' : plugin.running ? 'running' : 'stopped'
	);

	async function run(kind: NonNullable<typeof busy>, action: () => Promise<unknown>) {
		busy = kind;
		try {
			await action();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busy = null;
			onchange();
		}
	}

	let path = $derived({ params: { path: { id: plugin.id } } });

	/** Titles the plugin took over from another server: after disabling/uninstalling, ask what to do with them. */
	let copies = $state.raw<Schemas['CopySourceDto'] | null>(null);
	let copiesOpen = $state(false);

	async function askAboutCopies() {
		try {
			const list = await unwrap(session.client.GET('/api/v1/admin/metadata/copies'));
			copies = list.find((c) => c.source === plugin.id && c.movies + c.series > 0) ?? null;
			copiesOpen = copies !== null;
		} catch {
			// the question is just an extra help; converting is possible later on the Plugins page
		}
	}

	function toggle(enabled: boolean) {
		return run('toggle', async () => {
			await unwrap(
				enabled
					? session.client.POST('/api/v1/admin/plugins/{id}/enable', path)
					: session.client.POST('/api/v1/admin/plugins/{id}/disable', path)
			);
			if (!enabled) await askAboutCopies();
		});
	}

	function setAutoUpdate(enabled: boolean) {
		return run('auto', () =>
			unwrap(session.client.PUT('/api/v1/admin/plugins/{id}/auto-update', { ...path, body: { enabled } }))
		);
	}

	function uninstall() {
		return run('uninstall', async () => {
			await unwrap(
				session.client.DELETE('/api/v1/admin/plugins/{id}', { params: { path: { id: plugin.id }, query: { purge } } })
			);
			uninstallOpen = false;
			toast.success(t('plugins.uninstalled'));
			await askAboutCopies();
		});
	}
</script>

<article class="flex flex-col gap-4 rounded-2xl border border-line bg-surface p-5">
	<header class="flex items-start gap-4">
		<div class="flex size-11 shrink-0 items-center justify-center rounded-xl bg-surface-2 text-accent"><Package size={22} /></div>
		<div class="min-w-0 flex-1">
			<div class="flex flex-wrap items-center gap-2">
				<h3 class="font-semibold text-text">{plugin.name}</h3>
				<span class="text-sm text-muted">{plugin.version}</span>
				<Badge tone={status === 'running' ? 'success' : status === 'failed' ? 'danger' : undefined}>{t(`plugins.${status}`)}</Badge>
				<Badge>{t(`plugins.source.${plugin.source}`)}</Badge>
			</div>
			<p class="mt-0.5 text-xs text-faint">
				{plugin.id}
				{#if plugin.author}· {t('plugins.by', { author: plugin.author })}{/if}
				· {formatDateTime(plugin.updated_at)}
				{#if plugin.homepage}
					· <a class="inline-flex items-center gap-1 hover:text-accent" href={plugin.homepage} target="_blank" rel="noreferrer">
						{plugin.homepage.replace(/^https?:\/\//, '')}<ExternalLink size={11} />
					</a>
				{/if}
			</p>
		</div>
		<Switch label={t('plugins.enabled')} checked={plugin.enabled} disabled={busy !== null} onchange={toggle} />
	</header>

	{#if plugin.description}<p class="text-sm text-muted">{plugin.description}</p>{/if}
	{#if plugin.has_user_settings}
		<p class="text-xs text-faint">{t('plugins.userSettingsHint')}</p>
	{/if}

	{#if plugin.last_error && plugin.enabled}
		<p class="flex items-start gap-2 rounded-lg bg-danger/10 p-3 text-sm text-danger">
			<CircleAlert size={16} class="mt-0.5 shrink-0" />{plugin.last_error}
		</p>
	{/if}

	<div class="grid gap-3 sm:grid-cols-2">
		<div>
			<p class="mb-1.5 text-xs font-semibold tracking-wider text-faint uppercase">{t('plugins.permissions')}</p>
			<PluginPermissions permissions={plugin.permissions} compact />
		</div>
		{#if provides.length > 0}
			<div>
				<p class="mb-1.5 text-xs font-semibold tracking-wider text-faint uppercase">{t('plugins.capabilities')}</p>
				<p class="text-xs text-muted">{provides.join(' · ')}</p>
			</div>
		{/if}
	</div>

	<div class="flex flex-wrap items-center justify-end gap-2">
		{#if session.can(PERMISSIONS.pluginsInstall)}
			<div class="mr-auto">
				<Switch
					label={t('plugins.autoUpdate')}
					checked={plugin.auto_update}
					disabled={busy !== null}
					onchange={setAutoUpdate}
				/>
			</div>
		{/if}
		{#if updateVersion && session.can(PERMISSIONS.pluginsInstall)}
			<Button
				size="sm"
				variant="primary"
				loading={busy === 'update'}
				disabled={busy !== null}
				onclick={() => run('update', () => unwrap(session.client.POST('/api/v1/admin/plugins/{id}/update', path)))}
			>
				{#snippet icon()}<RefreshCw size={16} />{/snippet}
				{t('plugins.update', { version: updateVersion })}
			</Button>
		{/if}
		{#if settings && session.can(PERMISSIONS.pluginsConfigure)}
			<Button size="sm" variant="ghost" disabled={busy !== null} onclick={() => (settingsOpen = true)}>
				{#snippet icon()}<Settings size={16} />{/snippet}
				{t('plugins.settings')}
			</Button>
		{/if}
		{#if plugin.enabled && session.can(PERMISSIONS.pluginsConfigure)}
			<Button
				size="sm"
				variant="ghost"
				loading={busy === 'restart'}
				disabled={busy !== null}
				onclick={() => run('restart', () => unwrap(session.client.POST('/api/v1/admin/plugins/{id}/restart', path)))}
			>
				{#snippet icon()}<RotateCw size={16} />{/snippet}
				{t('plugins.restart')}
			</Button>
		{/if}
		{#if session.can(PERMISSIONS.pluginsInstall)}
			<Button size="sm" variant="ghost" disabled={busy !== null} onclick={() => (uninstallOpen = true)}>
				{#snippet icon()}<Trash2 size={16} />{/snippet}
				{t('plugins.uninstall')}
			</Button>
		{/if}
	</div>
</article>

<Dialog bind:open={uninstallOpen} title={t('plugins.uninstallTitle', { name: plugin.name })} size="sm">
	<div class="flex flex-col gap-4">
		<p class="text-sm text-muted">{t('plugins.uninstallMessage')}</p>
		<Switch label={t('plugins.purge')} hint={t('plugins.purgeHint')} bind:checked={purge} />
	</div>
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (uninstallOpen = false)}>{t('common.cancel')}</Button>
		<Button variant="danger" loading={busy === 'uninstall'} onclick={uninstall}>{t('plugins.uninstall')}</Button>
	{/snippet}
</Dialog>

{#if settings}
	<Dialog bind:open={settingsOpen} title={t('plugins.settingsTitle', { name: plugin.name })} size="md">
		<SettingsGroupCard group={settings} onsave={onsavesettings} plain />
	</Dialog>
{/if}

{#if copies}
	<ConvertCopiesDialog copy={copies} bind:open={copiesOpen} decide />
{/if}
