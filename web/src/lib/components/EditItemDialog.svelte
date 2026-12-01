<script lang="ts">
	import { ageOptions } from '#lib/roles.ts';
	import ExternalIdsEditor, { idChanges, idRows } from './ExternalIdsEditor.svelte';
	import MetadataSourcePicker from './MetadataSourcePicker.svelte';
	import { session } from '#lib/session.ts';
	import { LANGUAGES, errorMessage, i18n, t, unwrap, type Language, type Schemas } from '@kinovna/core';
	import { Button, Dialog, Field, SelectField, Switch, Tabs, TextField, toast } from '@kinovna/ui';
	import { ImageUp } from '@lucide/svelte';
	import { untrack } from 'svelte';

	type Item = Schemas['ItemDto'];
	type Texts = { title: string; overview: string; genres: string };

	let { item, open = $bindable(false), onsaved }: { item: Item; open?: boolean; onsaved: (item: Item) => void } = $props();

	/** Texts per language from the stored translations; a manual item without any starts in the current language. */
	function initialTexts(source: Item): Record<Language, Texts> {
		const empty = { title: '', overview: '', genres: '' };
		const out = Object.fromEntries(LANGUAGES.map((l) => [l, { ...empty }])) as Record<Language, Texts>;
		for (const tr of source.translations) {
			if ((LANGUAGES as readonly string[]).includes(tr.language)) {
				out[tr.language as Language] = { title: tr.title ?? '', overview: tr.overview ?? '', genres: tr.genres.join(', ') };
			}
		}
		if (source.translations.length === 0) {
			const current = (LANGUAGES as readonly string[]).includes(i18n.locale) ? (i18n.locale as Language) : 'en';
			out[current] = { title: source.title, overview: source.overview ?? '', genres: source.genres.join(', ') };
		}
		return out;
	}

	// svelte-ignore state_referenced_locally
	let original = initialTexts(item);
	let texts = $state(structuredClone(original));
	let language = $state<Language>((LANGUAGES as readonly string[]).includes(i18n.locale) ? (i18n.locale as Language) : 'en');
	// svelte-ignore state_referenced_locally
	let form = $state({
		original_title: item.original_title ?? '',
		year: item.year?.toString() ?? '',
		runtime: item.runtime_minutes?.toString() ?? '',
		age: item.age_rating?.toString() ?? '',
		adult: item.adult,
		lock: item.metadata_locked
	});
	// svelte-ignore state_referenced_locally
	const originalIds = idRows(item.external_ids);
	/** TMDB ID; `null` = removed (deleted on save). */
	let tmdb = $state<string | null>(untrack(() => item.tmdb_id?.toString() ?? null));
	let ids = $state(structuredClone(originalIds));
	let busy = $state(false);
	let uploading = $state<string | null>(null);

	let imageKinds = $derived(item.kind === 'episode' ? (['still'] as const) : (['poster', 'backdrop'] as const));
	let languageTabs = $derived(LANGUAGES.map((l) => ({ id: l, label: t(`languages.${l}`) })));

	const genreList = (value: string) => value.split(',').map((g) => g.trim()).filter(Boolean);
	const changed = (a: Texts, b: Texts) => a.title !== b.title || a.overview !== b.overview || a.genres !== b.genres;

	async function save(event: SubmitEvent) {
		event.preventDefault();
		busy = true;
		try {
			const patch = (body: Schemas['UpdateItem']) =>
				unwrap(session.client.PATCH('/api/v1/admin/items/{id}', { params: { path: { id: item.id } }, body }));
			let saved = await patch({
				original_title: form.original_title,
				year: form.year ? Number(form.year) : null,
				runtime_minutes: form.runtime ? Number(form.runtime) : null,
				age_rating: form.age === '' ? null : Number(form.age),
				adult: form.adult,
				external_ids: { ...idChanges(originalIds, ids), ...(item.tmdb_id != null && tmdb === null ? { tmdb: null } : {}) },
				lock: form.lock
			});
			// only languages the admin touched, so untouched ones keep falling back
			for (const lang of LANGUAGES) {
				const text = texts[lang];
				if (!changed(text, original[lang])) continue;
				saved = await patch({ language: lang, title: text.title, overview: text.overview, genres: genreList(text.genres) });
			}
			original = structuredClone($state.snapshot(texts));
			toast.success(t('common.saved'));
			open = false;
			onsaved(saved);
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busy = false;
		}
	}

	async function upload(kind: string, event: Event) {
		const input = event.currentTarget as HTMLInputElement;
		const file = input.files?.[0];
		input.value = '';
		if (!file) return;
		uploading = kind;
		try {
			const saved = await unwrap(
				session.client.PUT('/api/v1/admin/items/{id}/images/{kind}', {
					params: { path: { id: item.id, kind } },
					body: file as unknown as number[],
					bodySerializer: (body) => body as unknown as Blob,
					headers: { 'content-type': file.type || 'application/octet-stream' }
				})
			);
			toast.success(t('item.imageUploaded'));
			onsaved(saved);
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			uploading = null;
		}
	}
</script>

<Dialog bind:open title={t('item.editMetadata')} size="lg">
	<form id="edit-item" class="flex flex-col gap-5" onsubmit={save}>
		<section>
			<p class="mb-2 text-xs font-semibold tracking-wider text-faint uppercase">{t('item.textsIn')}</p>
			<Tabs tabs={languageTabs} bind:active={() => language, (v) => (language = v as Language)} />
			<div class="flex flex-col gap-4">
				<TextField label={t('item.title')} bind:value={texts[language].title} />
				<Field label={t('item.overview')} id="edit-overview">
					<textarea
						id="edit-overview"
						rows="5"
						bind:value={texts[language].overview}
						class="w-full rounded-lg border border-line bg-surface-2 p-3 text-sm text-text focus:border-accent focus:outline-none"
					></textarea>
				</Field>
				{#if item.kind === 'movie' || item.kind === 'series'}
					<TextField label={t('item.genres')} hint={t('item.genresHint')} bind:value={texts[language].genres} />
				{/if}
				<p class="text-xs text-muted">{t('item.textsHint')}</p>
			</div>
		</section>

		<section class="grid gap-4 border-t border-line pt-5 sm:grid-cols-2">
			<TextField label={t('item.originalTitle')} bind:value={form.original_title} />
			<TextField label={t('item.year')} type="number" bind:value={form.year} />
			<TextField label={t('item.runtimeMinutes')} type="number" bind:value={form.runtime} />
			{#if item.kind === 'movie' || item.kind === 'series'}
				<SelectField label={t('item.ageRating')} hint={t('item.ageRatingHint')} options={ageOptions(t('item.ageUnknown'))} bind:value={form.age} />
				<div class="flex items-end pb-2"><Switch label={t('parental.adult')} bind:checked={form.adult} /></div>
			{/if}
		</section>

		<section class="border-t border-line pt-5">
			<p class="mb-3 text-xs font-semibold tracking-wider text-faint uppercase">{t('item.externalIds')}</p>
			<ExternalIdsEditor bind:rows={ids} bind:tmdb />
		</section>

		{#if item.kind === 'movie' || item.kind === 'series'}
			<section class="border-t border-line pt-5">
				<MetadataSourcePicker {item} onswitched={() => (open = false)} />
			</section>
		{/if}

		<section class="border-t border-line pt-5">
			<p class="mb-3 text-xs font-semibold tracking-wider text-faint uppercase">{t('item.images')}</p>
			<div class="flex flex-wrap gap-4">
				{#each imageKinds as kind (kind)}
					{@const url = item.images[kind]}
					<label class="group relative flex w-40 cursor-pointer flex-col gap-2">
						<span class="text-sm text-muted">{t(`item.${kind}`)}</span>
						<span
							class={[
								'flex items-center justify-center overflow-hidden rounded-lg border border-dashed border-line bg-surface-2 text-faint group-hover:border-accent',
								kind === 'poster' ? 'aspect-[2/3]' : 'aspect-video'
							]}
						>
							{#if url}
								<img src="{url}&w=400" alt="" class="size-full object-cover" />
							{:else}
								<ImageUp size={24} />
							{/if}
						</span>
						<span class="text-xs text-accent">{uploading === kind ? t('common.loading') : t('item.uploadImage')}</span>
						<input type="file" accept="image/jpeg,image/png,image/webp" class="sr-only" disabled={uploading !== null} onchange={(e) => upload(kind, e)} />
					</label>
				{/each}
			</div>
		</section>

		<Switch label={t('item.lock')} bind:checked={form.lock} />
	</form>
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (open = false)}>{t('common.cancel')}</Button>
		<Button type="submit" form="edit-item" variant="primary" loading={busy}>{t('common.save')}</Button>
	{/snippet}
</Dialog>
