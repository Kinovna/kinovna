<script lang="ts">
	import ServerPath from '#lib/components/ServerPath.svelte';
	import { languageName } from '#lib/languages.ts';
	import { session } from '#lib/session.ts';
	import { versionName } from '#lib/versions.ts';
	import { PERMISSIONS, errorMessage, formatBytes, formatDuration, t, unwrap, type Schemas } from '@kinovna/core';
	import { Badge, Button, MediaBadges, confirm, toast } from '@kinovna/ui';
	import { AudioLines, Captions, ChevronDown, Download, FileSymlink, FileX, Globe, Pencil, Play, Plus, RefreshCw, Search, Trash2, Video, Wand } from '@lucide/svelte';
	import AddExternalDialog from './AddExternalDialog.svelte';
	import RelinkDialog from './RelinkDialog.svelte';
	import StreamEditDialog from './StreamEditDialog.svelte';
	import SubtitleSearchDialog from './SubtitleSearchDialog.svelte';
	import TrackActions from './TrackActions.svelte';

	type Version = Schemas['VersionDto'];
	type Stream = Schemas['StreamDto'];
	type External = Schemas['ExternalTrackDto'];
	type TrackAction = Schemas['TrackActionDto'];

	let {
		version,
		itemId,
		trackActions = [],
		playHref,
		onchange
	}: {
		version: Version;
		itemId: string;
		/** Extension actions on tracks (`capabilities.track_actions`). */
		trackActions?: TrackAction[];
		/** Link to play exactly this version (shown when the item has more versions). */
		playHref?: string;
		onchange: () => void;
	} = $props();

	let expanded = $state(false);
	let busy = $state<'reanalyze' | 'remove' | 'delete' | 'download' | null>(null);
	let editing = $state<Stream | null>(null);
	let editOpen = $state(false);
	let searchOpen = $state(false);
	let addOpen = $state(false);
	let relinkOpen = $state(false);
	/** Track (stream index or external id) with a request in flight. */
	let working = $state<string | null>(null);

	/**
	 * Download of the original (#59): a fresh signed link from the server, the browser saves the file
	 * (`Content-Disposition: attachment`); the desktop app passes `a[download]` to the system browser.
	 */
	async function download() {
		busy = 'download';
		try {
			const link = await unwrap(session.client.POST('/api/v1/files/{id}/download-link', { params: { path: { id: version.id } } }));
			const a = document.createElement('a');
			a.href = link.url;
			a.download = link.file_name;
			document.body.append(a);
			a.click();
			a.remove();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busy = null;
		}
	}

	/** Audio streams that already have a generated sidecar. */
	let generated = $derived(
		new Set(version.external_tracks.filter((x) => x.source === 'generated').map((x) => x.derived_from_stream))
	);

	function sourceLabel(x: External): string {
		if (x.source === 'generated') return t('item.file.sourceGenerated');
		return x.provider ?? x.source;
	}

	async function generateAudio(s: Stream) {
		working = `s${s.index}`;
		try {
			await unwrap(
				session.client.POST('/api/v1/admin/files/{id}/generate-audio', {
					params: { path: { id: version.id } },
					body: { stream_index: s.index }
				})
			);
			toast.success(t('item.file.audioQueued'));
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			working = null;
		}
	}

	async function removeTrack(x: External) {
		const ok = await confirm({
			title: t('item.file.removeTrack'),
			message: t('item.file.removeTrackConfirm'),
			confirmLabel: t('common.remove'),
			danger: true
		});
		if (!ok) return;
		working = x.id;
		try {
			await unwrap(session.client.DELETE('/api/v1/admin/external-tracks/{id}', { params: { path: { id: x.id } } }));
			onchange();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			working = null;
		}
	}

	/** Track actions applicable to a track of the given kind (text subtitles only where asked). */
	function actionsFor(kind: string, text: boolean): TrackAction[] {
		return trackActions.filter((a) => a.kinds.includes(kind) && (!a.text_only || text));
	}

	/** `emb_<file>_<index>` / `ext_<id>` as the server parses them (UUID without dashes). */
	const embRef = (s: Stream) => `emb_${version.id.replaceAll('-', '')}_${s.index}`;
	const extRef = (x: External) => `ext_${x.id.replaceAll('-', '')}`;

	let groups = $derived([
		{ kind: 'video', label: t('item.video'), icon: Video, streams: version.streams.filter((s) => s.kind === 'video') },
		{ kind: 'audio', label: t('item.audio'), icon: AudioLines, streams: version.streams.filter((s) => s.kind === 'audio') },
		{ kind: 'subtitle', label: t('item.subtitles'), icon: Captions, streams: version.streams.filter((s) => s.kind === 'subtitle') }
	]);

	function describe(s: Stream): string {
		if (s.kind === 'video') {
			return [s.codec.toUpperCase(), s.width && s.height ? `${s.width}×${s.height}` : null, s.bit_depth ? `${s.bit_depth}-bit` : null, s.hdr_formats.join(' + ').toUpperCase() || null, s.frame_rate ? `${s.frame_rate} fps` : null]
				.filter(Boolean)
				.join(' · ');
		}
		if (s.kind === 'audio') {
			return [s.codec_commercial ?? s.codec.toUpperCase(), s.channel_layout ?? (s.channels ? `${s.channels} ch` : null)].filter(Boolean).join(' · ');
		}
		return [s.codec, s.is_text === false ? 'image' : null].filter(Boolean).join(' · ');
	}

	async function reanalyze() {
		busy = 'reanalyze';
		try {
			await unwrap(session.client.POST('/api/v1/admin/files/{id}/reanalyze', { params: { path: { id: version.id } } }));
			toast.success(t('item.file.reanalyzed'));
			onchange();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busy = null;
		}
	}

	/** Delete from disk: only a file in a storage and with permission (the server verifies both again). */
	let canDeleteFromDisk = $derived(
		session.can(PERMISSIONS.libraryDelete) && session.can(PERMISSIONS.libraryDeleteFiles) && version.source?.kind === 'local' && !!version.source.rel_path
	);

	/** Double confirmation, then deletes the version and the file from disk. */
	async function deleteFromDisk() {
		const path = version.source?.rel_path ?? '';
		const first = await confirm({
			title: t('item.file.deleteFromDiskTitle'),
			message: t('item.file.deleteFromDiskConfirm', { path, root: version.source?.root_name ?? '?' }),
			confirmLabel: t('item.file.deleteFromDisk'),
			danger: true
		});
		if (!first) return;
		const second = await confirm({
			title: t('item.file.deleteFromDiskFinalTitle'),
			message: t('item.file.deleteFromDiskFinal', { name: path.slice(path.lastIndexOf('/') + 1) }),
			confirmLabel: t('item.file.deleteFromDiskConfirmLabel'),
			danger: true
		});
		if (!second) return;
		busy = 'delete';
		try {
			await unwrap(
				session.client.DELETE('/api/v1/admin/files/{id}', { params: { path: { id: version.id }, query: { delete_from_disk: true } } })
			);
			toast.success(t('item.file.deletedFromDisk'));
			onchange();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busy = null;
		}
	}

	async function remove() {
		const ok = await confirm({ title: t('item.file.remove'), message: t('item.file.removeConfirm'), confirmLabel: t('common.remove'), danger: true });
		if (!ok) return;
		busy = 'remove';
		try {
			await unwrap(session.client.DELETE('/api/v1/admin/files/{id}', { params: { path: { id: version.id } } }));
			onchange();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busy = null;
		}
	}
</script>

<article class="rounded-2xl border border-line bg-surface">
	<header class="flex flex-wrap items-center gap-x-4 gap-y-2 p-5">
		<div class="min-w-0 flex-1">
			<div class="flex flex-wrap items-center gap-2">
				<h3 class="font-semibold text-text">{versionName(version)}</h3>
				{#if version.remote}
					<span title={t('item.remoteHint')}><Badge tone="info"><Globe size={12} />{t('item.remote')}</Badge></span>
				{/if}
				{#if version.status !== 'ok'}<Badge tone="danger">{t(`item.status.${version.status}`)}</Badge>{/if}
			</div>
			<p class="mt-1 text-sm text-muted">
				{[formatDuration(version.duration_ms), formatBytes(version.size), version.container?.toUpperCase()].filter((v) => v && v !== '–').join(' · ')}
			</p>
			<div class="mt-2"><MediaBadges badges={version.badges} /></div>
		</div>
		<div class="flex items-center gap-1">
			{#if playHref && version.status === 'ok'}
				<Button size="sm" variant="ghost" href={playHref} title={t('player.playVersion')}>
					{#snippet icon()}<Play size={16} />{/snippet}
				</Button>
			{/if}
			{#if session.can(PERMISSIONS.playbackDownload) && version.status === 'ok'}
				<Button size="sm" variant="ghost" loading={busy === 'download'} onclick={download} title={t('player.download')}>
					{#snippet icon()}<Download size={16} />{/snippet}
				</Button>
			{/if}
			{#if session.can(PERMISSIONS.libraryEdit) && version.status !== 'ok' && version.source}
				<Button size="sm" variant="secondary" onclick={() => (relinkOpen = true)}>
					{#snippet icon()}<FileSymlink size={16} />{/snippet}
					{t('item.file.fixPath')}
				</Button>
			{/if}
			{#if session.can(PERMISSIONS.libraryEdit)}
				<Button size="sm" variant="ghost" loading={busy === 'reanalyze'} onclick={reanalyze} title={t('item.file.reanalyze')}>
					{#snippet icon()}<RefreshCw size={16} />{/snippet}
				</Button>
			{/if}
			{#if session.can(PERMISSIONS.libraryDelete)}
				<Button size="sm" variant="ghost" loading={busy === 'remove'} disabled={busy !== null} onclick={remove} title={t('item.file.remove')}>
					{#snippet icon()}<Trash2 size={16} />{/snippet}
				</Button>
			{/if}
			{#if canDeleteFromDisk}
				<Button size="sm" variant="ghost" class="text-danger" loading={busy === 'delete'} disabled={busy !== null} onclick={deleteFromDisk} title={t('item.file.deleteFromDisk')}>
					{#snippet icon()}<FileX size={16} />{/snippet}
				</Button>
			{/if}
			<Button size="sm" variant="ghost" onclick={() => (expanded = !expanded)} aria-expanded={expanded}>
				{t('item.streams')}
				<ChevronDown size={16} class={['transition-transform', { 'rotate-180': expanded }]} />
			</Button>
		</div>
	</header>

	{#if expanded}
		<div class="border-t border-line px-5 py-4">
			{#if version.source}
				{#if version.source.full_path}
					<ServerPath class="mb-4" fullPath={version.source.full_path} rootId={version.source.root_id} relPath={version.source.rel_path} />
				{:else}
					<p class="mb-4 truncate font-mono text-xs text-faint" title={version.source.rel_path ?? version.source.url ?? ''}>
						{version.source.kind === 'local' ? version.source.rel_path : version.source.url}
					</p>
				{/if}
				{#if version.source.transform_id}
					<p class="-mt-3 mb-4 text-xs text-faint">{t('item.transform')}: {version.source.transform_id}</p>
				{/if}
			{/if}
			<div class="grid gap-5 md:grid-cols-3">
				{#each groups as group (group.kind)}
					<div>
						<p class="mb-2 flex items-center gap-2 text-xs font-semibold tracking-wider text-faint uppercase">
							<group.icon size={14} />{group.label}
						</p>
						<ul class="flex flex-col gap-2">
							{#each group.streams as s (s.id)}
								<li class="group flex items-start gap-2 rounded-lg bg-surface-2 px-3 py-2 text-sm">
									<div class="min-w-0 flex-1">
										<p class="text-text">
											{group.kind === 'video' ? describe(s) : languageName(s.language)}
											{#if s.title}<span class="text-muted">· {s.title}</span>{/if}
										</p>
										{#if group.kind !== 'video'}<p class="text-xs text-muted">{describe(s)}</p>{/if}
										<div class="mt-1 flex flex-wrap gap-1">
											{#if s.is_default}<Badge>{t('item.default')}</Badge>{/if}
											{#if s.is_forced}<Badge tone="accent">{t('item.forced')}</Badge>{/if}
											{#if s.is_sdh}<Badge>{t('item.sdh')}</Badge>{/if}
											{#if s.is_commentary}<Badge>{t('item.commentary')}</Badge>{/if}
											{#if s.spatial !== 'none'}<Badge tone="info">{s.spatial === 'dtsx' ? 'DTS:X' : s.spatial === 'atmos' ? 'Atmos' : s.spatial}</Badge>{/if}
											{#if s.overridden.length > 0}<Badge tone="success">{t('item.file.overridden')}</Badge>{/if}
										</div>
									</div>
									{#if session.can(PERMISSIONS.audioGenerate) && group.kind === 'audio'}
										{#if generated.has(s.index)}
											<Badge tone="success">{t('item.file.audioExists')}</Badge>
										{:else}
											<button
												class="rounded p-1 text-faint opacity-0 group-hover:opacity-100 hover:text-text focus:opacity-100 disabled:opacity-50"
												aria-label={t('item.file.generateAudio')}
												title={t('item.file.generateAudio')}
												disabled={working === `s${s.index}`}
												onclick={() => generateAudio(s)}
											>
												<Wand size={14} />
											</button>
										{/if}
									{/if}
									{#if group.kind !== 'video'}
										<TrackActions
											{itemId}
											fileId={version.id}
											trackRef={embRef(s)}
											actions={actionsFor(group.kind, s.is_text !== false)}
											ondone={onchange}
										/>
									{/if}
									{#if session.can(PERMISSIONS.libraryEdit) && group.kind !== 'video'}
										<button
											class="rounded p-1 text-faint opacity-0 group-hover:opacity-100 hover:text-text focus:opacity-100"
											aria-label={t('item.file.editStream')}
											onclick={() => {
												editing = s;
												editOpen = true;
											}}
										>
											<Pencil size={14} />
										</button>
									{/if}
								</li>
							{:else}
								<li class="text-sm text-faint">{t('common.none')}</li>
							{/each}
						</ul>
					</div>
				{/each}
			</div>
			{#if version.external_tracks.length > 0 || session.canAny([PERMISSIONS.subtitlesUpload, PERMISSIONS.subtitlesDownload])}
				<div class="mt-5 mb-2 flex items-center gap-2">
					<p class="flex-1 text-xs font-semibold tracking-wider text-faint uppercase">{t('item.external')}</p>
					{#if session.can(PERMISSIONS.subtitlesUpload)}
						<Button size="sm" variant="ghost" onclick={() => (addOpen = true)}>
							{#snippet icon()}<Plus size={14} />{/snippet}
							{t('item.file.addSubtitles')}
						</Button>
					{/if}
					{#if session.can(PERMISSIONS.subtitlesDownload)}
						<Button size="sm" variant="ghost" onclick={() => (searchOpen = true)}>
							{#snippet icon()}<Search size={14} />{/snippet}
							{t('item.file.findSubtitles')}
						</Button>
					{/if}
				</div>
				<ul class="flex flex-wrap gap-2">
					{#each version.external_tracks as x (x.id)}
						<li class="group flex items-center gap-2 rounded-lg bg-surface-2 px-3 py-1.5 text-sm">
							{#if x.kind === 'audio'}<AudioLines size={14} class="text-faint" />{:else}<Captions size={14} class="text-faint" />{/if}
							<span class="text-text">{languageName(x.language)}</span>
							<span class="text-muted">· {x.codec} · {sourceLabel(x)}</span>
							{#if x.is_forced}<Badge tone="accent">{t('item.forced')}</Badge>{/if}
							<TrackActions
								{itemId}
								fileId={version.id}
								trackRef={extRef(x)}
								actions={actionsFor(x.kind, x.is_text)}
								ondone={onchange}
							/>
							{#if session.can(PERMISSIONS.subtitlesUpload)}
								<button
									class="rounded p-0.5 text-faint hover:text-danger disabled:opacity-50"
									aria-label={t('item.file.removeTrack')}
									title={t('item.file.removeTrack')}
									disabled={working === x.id}
									onclick={() => removeTrack(x)}
								>
									<Trash2 size={14} />
								</button>
							{/if}
						</li>
					{:else}
						<li class="text-sm text-faint">{t('common.none')}</li>
					{/each}
				</ul>
			{/if}
		</div>
	{/if}
</article>

{#if editing}
	{#key editing.id}
		<StreamEditDialog stream={editing} bind:open={editOpen} onsaved={onchange} />
	{/key}
{/if}

{#if searchOpen}
	<SubtitleSearchDialog fileId={version.id} bind:open={searchOpen} onadded={onchange} />
{/if}

{#if addOpen}
	<AddExternalDialog fileId={version.id} source={version.source} bind:open={addOpen} onadded={onchange} />
{/if}

{#if relinkOpen && version.source}
	<RelinkDialog fileId={version.id} source={version.source} bind:open={relinkOpen} onrelinked={onchange} />
{/if}
