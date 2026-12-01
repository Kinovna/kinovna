<script lang="ts">
	import InstallPluginDialog from '#lib/components/InstallPluginDialog.svelte';
	import CopiedTitles from '#lib/components/CopiedTitles.svelte';
	import PluginCard from '#lib/components/PluginCard.svelte';
	import PluginCatalogs from '#lib/components/PluginCatalogs.svelte';
	import PluginPermissions from '#lib/components/PluginPermissions.svelte';
	import { session } from '#lib/session.ts';
	import { PERMISSIONS, errorMessage, t, unwrap, type Schemas } from '@kinovna/core';
	import { Badge, Button, EmptyState, PageHeader, Spinner, Tabs, toast } from '@kinovna/ui';
	import { CircleAlert, Download, Package, Puzzle, RefreshCw, Store, Upload } from '@lucide/svelte';
	import { invalidate } from '$app/navigation';
	import { pluginPages } from '#lib/plugin-pages.svelte.ts';
	import type { PageProps } from './$types';

	type Entry = Schemas['CatalogEntryDto'];

	let { data }: PageProps = $props();

	let tab = $state('installed');
	let catalog = $state.raw<Schemas['CatalogDto'] | null>(null);
	let loadingCatalog = $state(false);
	let installOpen = $state(false);
	let installing = $state.raw<Entry | null>(null);
	/** Installing, updating and catalogs need `plugins.install`. */
	const canInstall = $derived(session.can(PERMISSIONS.pluginsInstall));
	/** Server settings of plugins and catalogs (shown here, not on the Settings page). */
	let settingsGroups = $state.raw<Schemas['SettingsGroup'][]>([]);
	let catalogs = $derived(
		(settingsGroups.find((g) => g.id === 'plugins')?.values['plugins.catalogs'] as Record<string, string> | undefined) ?? {}
	);

	async function loadSettings() {
		try {
			settingsGroups = (await unwrap(session.client.GET('/api/v1/admin/settings'))).groups;
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}
	loadSettings();

	async function saveSettings(values: Record<string, unknown>) {
		settingsGroups = (await unwrap(session.client.PUT('/api/v1/admin/settings', { body: { values, reset: [] } }))).groups;
	}

	async function saveCatalogs(value: Record<string, string>) {
		await saveSettings({ 'plugins.catalogs': value });
		await loadCatalog();
	}

	/** Newer catalog versions of installed plugins (shown on their cards). */
	let updates = $derived(
		new Map((catalog?.entries ?? []).filter((e) => e.update_available).map((e) => [e.id, e.latest_version ?? null]))
	);

	async function loadCatalog() {
		loadingCatalog = true;
		try {
			catalog = await unwrap(session.client.GET('/api/v1/admin/plugins/catalog'));
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			loadingCatalog = false;
		}
	}
	// updates are shown on the installed tab too
	loadCatalog();

	async function refresh() {
		await invalidate('kinovna:plugins');
		// a started or stopped plugin adds or removes its settings and pages
		await Promise.all([loadCatalog(), loadSettings(), pluginPages.refresh()]);
	}

	function openInstall(entry: Entry | null) {
		installing = entry;
		installOpen = true;
	}
</script>

<svelte:head><title>{t('plugins.title')} · {session.serverName}</title></svelte:head>

<PageHeader title={t('plugins.title')} description={t('plugins.description')}>
	{#snippet actions()}
		{#if canInstall}
			<Button variant="primary" onclick={() => openInstall(null)}>
				{#snippet icon()}<Upload size={16} />{/snippet}
				{t('plugins.upload')}
			</Button>
		{/if}
	{/snippet}
</PageHeader>

<Tabs
	tabs={[
		{ id: 'installed', label: `${t('plugins.installed')} (${data.plugins.length})` },
		...(canInstall ? [{ id: 'catalog', label: t('plugins.catalog') }] : [])
	]}
	bind:active={tab}
/>

{#if tab === 'installed'}
	<CopiedTitles />
	{#if data.plugins.length === 0}
		<EmptyState title={t('plugins.empty')} message={t('plugins.emptyHint')}>
			{#snippet icon()}<Puzzle size={40} />{/snippet}
			{#if canInstall}
			<div class="flex gap-2">
				<Button onclick={() => (tab = 'catalog')}>
					{#snippet icon()}<Store size={16} />{/snippet}
					{t('plugins.catalog')}
				</Button>
				<Button variant="primary" onclick={() => openInstall(null)}>
					{#snippet icon()}<Upload size={16} />{/snippet}
					{t('plugins.upload')}
				</Button>
			</div>
			{/if}
		</EmptyState>
	{:else}
		<div class="grid gap-4 xl:grid-cols-2">
			{#each data.plugins as plugin (plugin.id)}
				<PluginCard
					{plugin}
					updateVersion={updates.get(plugin.id) ?? null}
					settings={settingsGroups.find((g) => g.id === `plugin.${plugin.id}`) ?? null}
					onsavesettings={saveSettings}
					onchange={refresh}
				/>
			{/each}
		</div>
	{/if}
{:else}
	<div class="mb-6"><PluginCatalogs {catalogs} onsave={saveCatalogs} /></div>
	{#if loadingCatalog && !catalog}
		<div class="flex justify-center py-24 text-accent"><Spinner size={32} /></div>
	{:else if catalog}
	<div class="mb-4 flex flex-wrap items-center gap-3 text-sm text-muted">
		<span>{t('plugins.platform', { platform: catalog.platform })}</span>
		<span class="flex-1"></span>
		<Button size="sm" variant="ghost" loading={loadingCatalog} onclick={loadCatalog}>
			{#snippet icon()}<RefreshCw size={14} />{/snippet}
			{t('common.refresh')}
		</Button>
	</div>
	{#each catalog.errors as err (err.catalog_name)}
		<p class="mb-3 flex items-start gap-2 rounded-xl bg-danger/10 p-3 text-sm text-danger">
			<CircleAlert size={16} class="mt-0.5 shrink-0" />{t('plugins.catalogError', { name: err.catalog_name, error: err.error })}
		</p>
	{/each}
	{#if catalog.catalogs.length === 0}
		<EmptyState title={t('plugins.noCatalogs')} message={t('plugins.noCatalogsHint')}>
			{#snippet icon()}<Store size={40} />{/snippet}
		</EmptyState>
	{:else if catalog.entries.length === 0}
		<p class="text-sm text-muted">{t('plugins.catalogEmpty')}</p>
	{:else}
		<div class="grid gap-4 xl:grid-cols-2">
			{#each catalog.entries as entry (`${entry.catalog_name}/${entry.id}`)}
				<article class="flex gap-4 rounded-2xl border border-line bg-surface p-5">
					<div class="flex size-11 shrink-0 items-center justify-center rounded-xl bg-surface-2 text-accent"><Package size={22} /></div>
					<div class="min-w-0 flex-1">
						<div class="flex flex-wrap items-center gap-2">
							<h3 class="font-semibold text-text">{entry.name}</h3>
							{#if entry.latest_version}<span class="text-sm text-muted">{t('plugins.latest', { version: entry.latest_version })}</span>{/if}
							<Badge>{entry.catalog_name}</Badge>
						</div>
						{#if entry.author}<p class="text-xs text-faint">{t('plugins.by', { author: entry.author })}</p>{/if}
						{#if entry.description}<p class="mt-2 text-sm text-muted">{entry.description}</p>{/if}
						<div class="mt-3"><PluginPermissions permissions={entry.permissions} compact /></div>
						<div class="mt-4 flex justify-end">
							{#if !entry.latest_version}
								<span class="text-xs text-faint">{t('plugins.notForPlatform')}</span>
							{:else if entry.update_available}
								<Button size="sm" variant="primary" onclick={() => openInstall(entry)}>
									{#snippet icon()}<RefreshCw size={16} />{/snippet}
									{t('plugins.update', { version: entry.latest_version })}
								</Button>
							{:else if entry.installed_version}
								<Badge tone="success">{t('plugins.upToDate')}</Badge>
							{:else}
								<Button size="sm" variant="primary" onclick={() => openInstall(entry)}>
									{#snippet icon()}<Download size={16} />{/snippet}
									{t('plugins.install')}
								</Button>
							{/if}
						</div>
					</div>
				</article>
			{/each}
		</div>
	{/if}
	{/if}
{/if}

{#if installOpen}
	{#key installing}
		<InstallPluginDialog bind:open={installOpen} entry={installing} oninstalled={refresh} />
	{/key}
{/if}
