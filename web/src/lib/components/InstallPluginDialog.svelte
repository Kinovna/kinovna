<script lang="ts">
	import { session } from '#lib/session.ts';
	import { errorMessage, formatBytes, t, unwrap, type Schemas } from '@kinovna/core';
	import { Button, Dialog, Spinner, toast } from '@kinovna/ui';
	import { Package, TriangleAlert, Upload } from '@lucide/svelte';
	import PluginPermissions from './PluginPermissions.svelte';

	type Entry = Schemas['CatalogEntryDto'];

	/** Summary shown before installing (from the package or the catalog). */
	interface Summary {
		name: string;
		version: string;
		author: string;
		description: string;
		permissions: string[];
		installedVersion: string | null;
	}

	/**
	 * Installs a plugin after the admin has seen what it is and which permissions it wants:
	 * an uploaded package (`entry` empty) or a catalog entry.
	 */
	let {
		open = $bindable(false),
		entry = null,
		oninstalled
	}: { open?: boolean; entry?: Entry | null; oninstalled: () => void } = $props();

	let file = $state.raw<File | null>(null);
	let inspected = $state.raw<Schemas['PackageDto'] | null>(null);
	let reading = $state(false);
	let busy = $state(false);

	let summary = $derived<Summary | null>(
		entry
			? {
					name: entry.name,
					version: entry.latest_version ?? '',
					author: entry.author,
					description: entry.description,
					permissions: entry.permissions,
					installedVersion: entry.installed_version ?? null
				}
			: inspected && {
					name: inspected.name,
					version: inspected.version,
					author: inspected.author,
					description: inspected.description,
					permissions: inspected.permissions,
					installedVersion: inspected.installed_version ?? null
				}
	);

	/** The package as the raw request body. */
	function zip(body: File) {
		return {
			body: body as unknown as number[],
			bodySerializer: (b: unknown) => b as Blob,
			headers: { 'content-type': 'application/zip' }
		};
	}

	async function choose(e: Event & { currentTarget: HTMLInputElement }) {
		const picked = e.currentTarget.files?.[0] ?? null;
		e.currentTarget.value = '';
		if (!picked) return;
		file = picked;
		inspected = null;
		reading = true;
		try {
			inspected = await unwrap(session.client.POST('/api/v1/admin/plugins/inspect', zip(picked)));
		} catch (err) {
			file = null;
			toast.error(errorMessage(err));
		} finally {
			reading = false;
		}
	}

	async function install() {
		busy = true;
		try {
			const plugin = entry
				? await unwrap(
						session.client.POST('/api/v1/admin/plugins/install', { body: { catalog_url: entry.catalog_url, id: entry.id } })
					)
				: file
					? await unwrap(session.client.POST('/api/v1/admin/plugins/upload', zip(file)))
					: null;
			if (plugin) toast.success(t('plugins.installed_ok', { name: plugin.name, version: plugin.version }));
			open = false;
			oninstalled();
		} catch (err) {
			toast.error(errorMessage(err));
			// installed but not started: the list shows the error
			oninstalled();
		} finally {
			busy = false;
		}
	}
</script>

<Dialog bind:open title={t('plugins.installTitle')} size="md">
	<div class="flex flex-col gap-5">
		{#if !entry}
			<label
				class="flex cursor-pointer items-center justify-center gap-2 rounded-xl border border-dashed border-line px-4 py-6 text-sm text-muted hover:border-accent hover:text-text"
			>
				<Upload size={18} />
				{file ? `${file.name} · ${formatBytes(file.size)}` : t('plugins.chooseFile')}
				<input type="file" class="sr-only" accept=".zip,application/zip" onchange={choose} />
			</label>
		{/if}

		{#if reading}
			<div class="flex items-center justify-center gap-2 py-4 text-sm text-muted"><Spinner size={18} />{t('plugins.reading')}</div>
		{:else if summary}
			<div class="flex gap-4">
				<div class="flex size-12 shrink-0 items-center justify-center rounded-xl bg-surface-2 text-accent"><Package size={24} /></div>
				<div class="min-w-0">
					<p class="font-semibold text-text">{summary.name}</p>
					<p class="text-sm text-muted">
						{t('plugins.version', { version: summary.version })}
						{#if summary.author}· {t('plugins.by', { author: summary.author })}{/if}
					</p>
					{#if summary.installedVersion}
						<p class="text-xs text-accent">{t('plugins.replaces', { version: summary.installedVersion })}</p>
					{/if}
					{#if summary.description}<p class="mt-2 text-sm text-muted">{summary.description}</p>{/if}
				</div>
			</div>
			<section>
				<p class="mb-2 text-xs font-semibold tracking-wider text-faint uppercase">{t('plugins.permissions')}</p>
				<PluginPermissions permissions={summary.permissions} />
			</section>
			<p class="flex items-start gap-2 rounded-xl border border-accent/30 bg-accent/10 p-3 text-sm text-text">
				<TriangleAlert size={16} class="mt-0.5 shrink-0 text-accent" />
				{t('plugins.warning')}
			</p>
		{/if}
	</div>
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (open = false)}>{t('common.cancel')}</Button>
		<Button variant="primary" loading={busy} disabled={!summary || reading} onclick={install}>{t('plugins.install')}</Button>
	{/snippet}
</Dialog>
