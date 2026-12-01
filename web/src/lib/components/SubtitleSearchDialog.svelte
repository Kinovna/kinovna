<script lang="ts">
	import { languageName, languageOptions } from '#lib/languages.ts';
	import { session } from '#lib/session.ts';
	import { errorMessage, t, unwrap, type Schemas } from '@kinovna/core';
	import { Badge, Button, Dialog, SelectField, Spinner, toast } from '@kinovna/ui';
	import { Download, Search } from '@lucide/svelte';

	type Candidate = Schemas['SubtitleCandidateDto'];

	/** Subtitle search across all `SubtitleProvider` extensions for one version. */
	let {
		fileId,
		open = $bindable(false),
		onadded
	}: { fileId: string; open?: boolean; onadded: () => void } = $props();

	let language = $state('');
	let providers = $state.raw<string[] | null>(null);
	let results = $state.raw<Candidate[] | null>(null);
	let searching = $state(false);
	let adding = $state<string | null>(null);

	const key = (c: Candidate) => `${c.provider}/${c.id}`;

	/** Loads installed providers and searches in the admin's languages when the dialog opens. */
	function init(_node: HTMLElement) {
		void (async () => {
			try {
				providers = (await unwrap(session.client.GET('/api/v1/admin/subtitle-providers'))).providers;
				if (providers.length > 0) await search();
			} catch (e) {
				toast.error(errorMessage(e));
			}
		})();
	}

	async function search() {
		searching = true;
		try {
			results = await unwrap(
				session.client.GET('/api/v1/admin/files/{id}/subtitles/search', {
					params: { path: { id: fileId }, query: { lang: language || undefined } }
				})
			);
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			searching = false;
		}
	}

	async function add(candidate: Candidate) {
		adding = key(candidate);
		try {
			await unwrap(session.client.POST('/api/v1/admin/files/{id}/subtitles', { params: { path: { id: fileId } }, body: candidate }));
			toast.success(t('item.file.subtitleAdded'));
			open = false;
			onadded();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			adding = null;
		}
	}
</script>

<Dialog bind:open title={t('item.file.findSubtitles')} size="md">
	<div class="flex flex-col gap-4" {@attach init}>
		{#if providers === null}
			<div class="flex justify-center py-6"><Spinner /></div>
		{:else if providers.length === 0}
			<p class="text-sm text-muted">{t('item.file.noProviders')}</p>
		{:else}
			<div class="flex items-end gap-2">
				<div class="flex-1">
					<SelectField
						label={t('item.file.searchLanguages')}
						options={[{ value: '', label: t('item.file.myLanguages') }, ...languageOptions()]}
						bind:value={language}
					/>
				</div>
				<Button variant="secondary" loading={searching} onclick={search}>
					{#snippet icon()}<Search size={16} />{/snippet}
					{t('item.file.search')}
				</Button>
			</div>
			{#if results && results.length === 0 && !searching}
				<p class="text-sm text-muted">{t('item.file.noResults')}</p>
			{:else if results}
				<ul class="flex max-h-96 flex-col gap-2 overflow-y-auto">
					{#each results as c (key(c))}
						<li class="flex items-center gap-3 rounded-lg bg-surface-2 px-3 py-2 text-sm">
							<div class="min-w-0 flex-1">
								<p class="truncate text-text" title={c.title}>{c.title}</p>
								<div class="mt-1 flex flex-wrap items-center gap-1 text-xs text-muted">
									{languageName(c.lang)} · {c.format.toUpperCase()} · {c.provider}
									{#if c.release_match}<Badge tone="success">{t('item.file.releaseMatch')}</Badge>{/if}
									{#if c.is_forced}<Badge tone="accent">{t('item.forced')}</Badge>{/if}
									{#if c.is_sdh}<Badge>{t('item.sdh')}</Badge>{/if}
								</div>
							</div>
							<Button size="sm" variant="ghost" loading={adding === key(c)} disabled={adding !== null} onclick={() => add(c)}>
								{#snippet icon()}<Download size={16} />{/snippet}
								{t('item.file.download')}
							</Button>
						</li>
					{/each}
				</ul>
			{/if}
		{/if}
	</div>
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (open = false)}>{t('common.close')}</Button>
	{/snippet}
</Dialog>
