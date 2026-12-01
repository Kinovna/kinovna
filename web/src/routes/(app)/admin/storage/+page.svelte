<script lang="ts">
	import AttentionDialog from '#lib/components/AttentionDialog.svelte';
	import ExcludedFoldersDialog from '#lib/components/ExcludedFoldersDialog.svelte';
	import FolderPicker from '#lib/components/FolderPicker.svelte';
	import { liveReload } from '#lib/live.svelte.ts';
	import { session } from '#lib/session.ts';
	import { errorMessage, formatBytes, t, unwrap, type Schemas } from '@kinovna/core';
	import { Badge, Button, Dialog, EmptyState, PageHeader, Spinner, Switch, TextField, confirm, toast } from '@kinovna/ui';
	import { EyeOff, HardDrive, Plus, Power, ScanSearch, Trash2 } from '@lucide/svelte';

	type Root = Schemas['RootDto'];

	let roots = $state.raw<Root[] | null>(null);

	let addOpen = $state(false);
	let form = $state({ name: '', path: '', writable: false, scan_enabled: false, watch_enabled: false });
	let busy = $state(false);
	/** Storage whose excluded folders are being edited. */
	let excludedRoot = $state.raw<Root | null>(null);
	let excludedOpen = $state(false);

	/** Storage whose missing files are shown. */
	let missingRoot = $state.raw<Root | null>(null);
	let missingShow = $state<'files' | null>(null);

	function openMissing(root: Root) {
		missingRoot = root;
		missingShow = 'files';
	}

	function openExcluded(root: Root) {
		excludedRoot = root;
		excludedOpen = true;
	}

	async function load() {
		try {
			roots = await unwrap(session.client.GET('/api/v1/admin/roots'));
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}
	load();

	function openAdd() {
		form = { name: '', path: '', writable: false, scan_enabled: false, watch_enabled: false };
		addOpen = true;
	}

	async function add() {
		busy = true;
		try {
			await unwrap(session.client.POST('/api/v1/admin/roots', { body: { ...form, name: form.name.trim() || form.path } }));
			addOpen = false;
			await load();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busy = false;
		}
	}

	async function update(root: Root, body: Schemas['UpdateRoot']) {
		try {
			await unwrap(session.client.PUT('/api/v1/admin/roots/{id}', { params: { path: { id: root.id } }, body }));
			await load();
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}

	async function toggleActive(root: Root) {
		if (root.active) {
			const ok = await confirm({ title: t('storage.deactivate'), message: t('storage.deactivateConfirm', { name: root.name }) });
			if (!ok) return;
		}
		await update(root, { active: !root.active });
	}

	async function remove(root: Root) {
		const ok = await confirm({
			title: t('storage.deletePermanent'),
			message: t('storage.deletePermanentConfirm', { name: root.name }),
			confirmLabel: t('common.delete'),
			danger: true
		});
		if (!ok) return;
		try {
			await unwrap(
				session.client.DELETE('/api/v1/admin/roots/{id}', { params: { path: { id: root.id }, query: { permanent: true } } })
			);
			await load();
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}

	async function scan(root: Root) {
		try {
			await unwrap(session.client.POST('/api/v1/admin/roots/{id}/scan', { params: { path: { id: root.id } } }));
			toast.success(t('storage.scanStarted'));
			await load();
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}

	/** Storages that are scanned (active ones with scheduled scanning enabled). */
	let scannable = $derived((roots ?? []).filter((r) => r.active && r.scan_enabled));
	let startingAll = $state(false);

	/** Scan of all such storages in sequence (the Scan storage folders job, result in history). */
	async function scanAll() {
		startingAll = true;
		try {
			await unwrap(session.client.POST('/api/v1/admin/tasks/{id}/run', { params: { path: { id: 'scan_libraries' } } }));
			toast.success(t('storage.scanAllStarted', { count: scannable.length }));
			await load();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			startingAll = false;
		}
	}

	liveReload(['scan_finished', 'pending_added', 'file_added', 'file_status_changed'], () => load());

	let scanning = $derived((roots ?? []).filter((r) => r.scan?.running).map((r) => r.id));

	// refresh while a scan runs; announce each finished scan
	$effect(() => {
		if (scanning.length === 0) return;
		const running = [...scanning];
		const timer = setInterval(async () => {
			await load();
			for (const id of running) {
				const done = roots?.find((r) => r.id === id && r.scan && !r.scan.running);
				if (done?.scan && !done.scan.error) {
					toast.success(t('storage.scanDone', { count: done.scan.added }));
					if (done.scan.imported > 0) toast.success(t('storage.scanImported', { count: done.scan.imported }));
				}
			}
		}, 1500);
		return () => clearInterval(timer);
	});

	function used(root: Root) {
		const disk = root.status.disk;
		return disk && disk.total_bytes > 0 ? 1 - disk.free_bytes / disk.total_bytes : 0;
	}
</script>

<svelte:head><title>{t('storage.title')} · {session.serverName}</title></svelte:head>

<PageHeader title={t('storage.title')} description={t('storage.description')}>
	{#snippet actions()}
		<Button
			variant="secondary"
			disabled={scannable.length === 0 || scanning.length > 0}
			loading={startingAll || scanning.length > 0}
			title={scannable.length === 0 ? t('storage.scanAllNone') : t('storage.scanAllHint')}
			onclick={scanAll}
		>
			{#snippet icon()}<ScanSearch size={18} />{/snippet}
			{t('storage.scanAll', { count: scannable.length })}
		</Button>
		<Button variant="primary" onclick={openAdd}>
			{#snippet icon()}<Plus size={18} />{/snippet}
			{t('storage.add')}
		</Button>
	{/snippet}
</PageHeader>

{#if roots === null}
	<div class="flex justify-center py-24 text-accent"><Spinner size={32} /></div>
{:else if roots.length === 0}
	<EmptyState title={t('storage.empty')}>
		{#snippet icon()}<HardDrive size={40} />{/snippet}
		<Button variant="primary" onclick={openAdd}>{t('storage.add')}</Button>
	</EmptyState>
{:else}
	<div class="grid gap-4 lg:grid-cols-2">
		{#each roots as root (root.id)}
			<article class={['rounded-2xl border border-line bg-surface p-5', { 'opacity-60': !root.active }]}>
				<header class="flex items-start gap-3">
					<div class="rounded-xl bg-accent/10 p-2.5 text-accent"><HardDrive size={22} /></div>
					<div class="min-w-0 flex-1">
						<h3 class="font-semibold text-text">{root.name}</h3>
						<p class="truncate font-mono text-xs text-faint" title={root.mount_path}>{root.mount_path}</p>
					</div>
					<div class="flex gap-1">
						{#if !root.active}<Badge>{t('storage.inactive')}</Badge>{/if}
						{#if !root.status.available}<Badge tone="danger">{t('storage.unavailable')}</Badge>{/if}
					</div>
				</header>

				{#if root.status.disk}
					<div class="mt-4">
						<div class="h-2 overflow-hidden rounded-full bg-surface-3">
							<div class="h-full rounded-full bg-accent" style:width="{Math.round(used(root) * 100)}%"></div>
						</div>
						<p class="mt-1.5 text-xs text-muted">
							{t('storage.free', { free: formatBytes(root.status.disk.free_bytes), total: formatBytes(root.status.disk.total_bytes) })}
						</p>
					</div>
				{/if}
				<p class="mt-3 text-sm text-muted">
					{t('storage.files', { count: root.status.files })}
					{#if root.status.missing > 0}
							· <button type="button" class="cursor-pointer text-danger hover:underline" onclick={() => openMissing(root)}>{t('storage.missing', { count: root.status.missing })}</button>
						{/if}
					{#if root.status.pending > 0}
						· <a href="/admin/pending?root={root.id}" class="text-accent hover:underline">{t('storage.pending', { count: root.status.pending })}</a>
					{/if}
				</p>
				{#if root.scan && !root.scan.running}
					<p class={['mt-1 text-xs', root.scan.error ? 'text-danger' : 'text-faint']}>
						{root.scan.error
							? t('storage.scanFailed', { error: root.scan.error })
							: t('storage.lastScan', { found: root.scan.found, added: root.scan.added, imported: root.scan.imported })}
					</p>
				{/if}

				{#if root.excluded_paths.length > 0}
					<p class="mt-1 flex items-start gap-1.5 text-xs text-faint">
						<EyeOff size={13} class="mt-0.5 shrink-0" />
						<span>{t('storage.excluded.summary', { list: root.excluded_paths.join(', ') })}</span>
					</p>
				{/if}

				<div class="mt-4 grid gap-3 border-t border-line pt-4 sm:grid-cols-2">
					<Switch label={t('storage.writable')} checked={root.writable} disabled={!root.active} onchange={() => update(root, { writable: !root.writable })} />
					<Switch label={t('storage.scan')} checked={root.scan_enabled} disabled={!root.active} onchange={() => update(root, { scan_enabled: !root.scan_enabled })} />
					<Switch label={t('storage.watch')} checked={root.watch_enabled} disabled={!root.active} onchange={() => update(root, { watch_enabled: !root.watch_enabled })} />
				</div>

				<footer class="mt-4 flex justify-end gap-2">
					{#if root.active}
						<Button size="sm" variant="ghost" loading={root.scan?.running} onclick={() => scan(root)}>
							{#snippet icon()}<ScanSearch size={16} />{/snippet}
							{root.scan?.running ? t('storage.scanning') : t('storage.scanNow')}
						</Button>
					{/if}
					<Button size="sm" variant="ghost" disabled={!root.status.available} onclick={() => openExcluded(root)}>
						{#snippet icon()}<EyeOff size={16} />{/snippet}
						{t('storage.excluded.button')}
					</Button>
					<Button size="sm" variant="ghost" onclick={() => toggleActive(root)}>
						{#snippet icon()}<Power size={16} />{/snippet}
						{root.active ? t('storage.deactivate') : t('storage.activate')}
					</Button>
					{#if root.status.files === 0}
						<Button size="sm" variant="danger" onclick={() => remove(root)}>
							{#snippet icon()}<Trash2 size={16} />{/snippet}
							{t('storage.deletePermanent')}
						</Button>
					{/if}
				</footer>
			</article>
		{/each}
	</div>
{/if}

{#if missingRoot && missingShow}
	<AttentionDialog bind:show={missingShow} root={{ id: missingRoot.id, name: missingRoot.name }} onchange={load} />
{/if}

{#if excludedRoot}
	{#key excludedRoot.id}
		<ExcludedFoldersDialog root={excludedRoot} bind:open={excludedOpen} onsaved={load} />
	{/key}
{/if}

<Dialog bind:open={addOpen} title={t('storage.add')} size="lg">
	<div class="flex flex-col gap-4">
		{#if form.path}
			<TextField label={t('storage.name')} bind:value={form.name} />
			<div class="flex items-end gap-2">
				<div class="flex-1"><TextField label={t('storage.path')} value={form.path} readonly /></div>
				<Button variant="ghost" onclick={() => (form.path = '')}>{t('storage.browse')}</Button>
			</div>
			<Switch label={t('storage.writable')} hint={t('storage.writableHint')} bind:checked={form.writable} />
			<Switch label={t('storage.scan')} hint={t('storage.scanHint')} bind:checked={form.scan_enabled} />
			<Switch label={t('storage.watch')} hint={t('storage.watchHint')} bind:checked={form.watch_enabled} />
		{:else}
			<p class="text-sm text-muted">{t('storage.pickFolder')}</p>
			<FolderPicker
				onpick={(path, name) => {
					form.path = path;
					form.name ||= name;
				}}
			/>
		{/if}
	</div>
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (addOpen = false)}>{t('common.cancel')}</Button>
		<Button variant="primary" disabled={!form.path} loading={busy} onclick={add}>{t('common.add')}</Button>
	{/snippet}
</Dialog>
