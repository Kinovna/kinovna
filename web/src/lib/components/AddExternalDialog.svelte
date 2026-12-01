<script lang="ts">
	import { languageOptions } from '#lib/languages.ts';
	import { session } from '#lib/session.ts';
	import { errorMessage, formatBytes, t, unwrap, type Schemas } from '@kinovna/core';
	import { Button, Dialog, SelectField, Spinner, TextField, toast } from '@kinovna/ui';
	import { FolderOpen, Upload, X } from '@lucide/svelte';
	import ExternalCandidateList from './ExternalCandidateList.svelte';
	import FileBrowser from './FileBrowser.svelte';

	type Candidate = Schemas['ExternalCandidate'];

	/**
	 * Attaches subtitles to a version: files next to the video, any file from the storage folder,
	 * files uploaded from the computer, or subtitles from a link.
	 */
	let {
		fileId,
		source,
		open = $bindable(false),
		onadded
	}: { fileId: string; source?: Schemas['SourceDto'] | null; open?: boolean; onadded: () => void } = $props();

	let candidates = $state.raw<Candidate[] | null>(null);
	let selected = $state<string[]>([]);
	let browsing = $state(false);
	let picked = $state<string[]>([]);
	let uploads = $state.raw<File[]>([]);
	let url = $state('');
	/** Language for picked, uploaded and linked files; empty = detect from text. */
	let language = $state('');
	let busy = $state(false);

	let rootId = $derived(source?.kind === 'local' ? source.root_id : null);
	let folder = $derived(source?.rel_path?.split('/').slice(0, -1).join('/') ?? '');
	let ready = $derived(selected.length + picked.length + uploads.length > 0 || url.trim() !== '');
	let languages = $derived([{ value: '', label: t('item.file.languageAuto') }, ...languageOptions()]);

	/** Loads files next to the video when the dialog opens; all are preselected. */
	function init(_node: HTMLElement) {
		void (async () => {
			try {
				candidates = await unwrap(
					session.client.GET('/api/v1/admin/files/{id}/external-candidates', { params: { path: { id: fileId } } })
				);
				selected = candidates.map((c) => c.rel_path);
			} catch (e) {
				candidates = [];
				toast.error(errorMessage(e));
			}
		})();
	}

	function addUploads(e: Event & { currentTarget: HTMLInputElement }) {
		const files = [...(e.currentTarget.files ?? [])];
		uploads = [...uploads, ...files.filter((f) => !uploads.some((u) => u.name === f.name))];
		e.currentTarget.value = '';
	}

	async function upload(file: File) {
		await unwrap(
			session.client.POST('/api/v1/admin/files/{id}/subtitles/upload', {
				params: { path: { id: fileId }, query: { name: file.name, language: language || undefined } },
				body: file as unknown as number[],
				bodySerializer: (body) => body as unknown as Blob,
				headers: { 'content-type': 'application/octet-stream' }
			})
		);
	}

	async function save() {
		const lang = language || null;
		const local = [
			...(candidates ?? [])
				.filter((c) => selected.includes(c.rel_path))
				.map((c) => ({ type: 'local' as const, root_id: c.root_id, rel_path: c.rel_path, language: c.language, forced: c.is_forced })),
			...(rootId ? picked.map((rel_path) => ({ type: 'local' as const, root_id: rootId, rel_path, language: lang })) : [])
		];
		const link = url.trim() ? [{ type: 'http' as const, url: url.trim(), language: lang }] : [];
		busy = true;
		try {
			const tracks = [...local, ...link];
			if (tracks.length > 0) {
				await unwrap(
					session.client.POST('/api/v1/admin/files/{id}/external-tracks', {
						params: { path: { id: fileId } },
						body: { tracks }
					})
				);
			}
			for (const file of uploads) await upload(file);
			toast.success(t('item.file.tracksAdded'));
			open = false;
			onadded();
		} catch (e) {
			toast.error(errorMessage(e));
			// whatever got stored is shown after the refresh
			onadded();
		} finally {
			busy = false;
		}
	}
</script>

{#snippet heading(text: string)}
	<p class="mb-2 text-xs font-semibold tracking-wider text-faint uppercase">{text}</p>
{/snippet}

<Dialog bind:open title={t('item.file.addSubtitles')} size="lg">
	<div class="flex flex-col gap-6" {@attach init}>
		<section>
			{@render heading(t('item.file.foundNextToFile'))}
			{#if candidates === null}
				<div class="flex justify-center py-4"><Spinner /></div>
			{:else if candidates.length === 0}
				<p class="text-sm text-muted">{t('item.file.nothingNextToFile')}</p>
			{:else}
				<ExternalCandidateList {candidates} bind:selected />
			{/if}
		</section>

		{#if rootId}
			<section>
				<div class="mb-2 flex items-center gap-2">
					<p class="flex-1 text-xs font-semibold tracking-wider text-faint uppercase">{t('item.file.fromFolder')}</p>
					{#if !browsing}
						<Button size="sm" variant="ghost" onclick={() => (browsing = true)}>
							{#snippet icon()}<FolderOpen size={14} />{/snippet}
							{t('item.file.browseFolder')}
						</Button>
					{/if}
				</div>
				{#if browsing}
					<FileBrowser {rootId} files="tracks" start={folder} bind:selected={picked} />
				{/if}
			</section>
		{/if}

		<section>
			{@render heading(t('item.file.fromComputer'))}
			<label
				class="flex cursor-pointer items-center justify-center gap-2 rounded-xl border border-dashed border-line px-4 py-4 text-sm text-muted hover:border-accent hover:text-text"
			>
				<Upload size={16} />
				{t('item.file.chooseFiles')}
				<input type="file" class="sr-only" accept=".srt,.ass,.ssa,.vtt" multiple onchange={addUploads} />
			</label>
			{#if uploads.length > 0}
				<ul class="mt-2 flex flex-col gap-1">
					{#each uploads as file (file.name)}
						<li class="flex items-center gap-2 rounded-lg bg-surface-2 px-3 py-1.5 text-sm">
							<span class="flex-1 truncate text-text">{file.name}</span>
							<span class="text-xs text-faint">{formatBytes(file.size)}</span>
							<button
								class="rounded p-0.5 text-faint hover:text-danger"
								aria-label={t('common.remove')}
								onclick={() => (uploads = uploads.filter((u) => u !== file))}
							>
								<X size={14} />
							</button>
						</li>
					{/each}
				</ul>
			{/if}
		</section>

		<section>
			{@render heading(t('item.file.fromLink'))}
			<TextField label={t('item.file.subtitleUrl')} type="url" placeholder="https://" bind:value={url} />
		</section>

		{#if picked.length + uploads.length > 0 || url.trim() !== ''}
			<SelectField label={t('item.file.language')} options={languages} bind:value={language} />
		{/if}
	</div>
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (open = false)}>{t('common.cancel')}</Button>
		<Button variant="primary" loading={busy} disabled={!ready} onclick={save}>{t('common.add')}</Button>
	{/snippet}
</Dialog>
