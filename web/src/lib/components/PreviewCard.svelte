<script module lang="ts">
	/** Targets "new episode" (an episode missing from the series metadata) and "special" (a new episode in season 0). */
	export const NEW_EPISODE = 'new-episode';
	export const SPECIAL = 'special';

	export interface PreviewChoice {
		include: boolean;
		target: string;
		label: string;
		external: string[];
		forced: number[];
		generateAudio: boolean;
		/** New episode (`target` = `NEW_EPISODE`): season, episode and title, prefilled from the file name. */
		episode?: { season: string; number: string; title: string };
	}
</script>

<script lang="ts">
	import { languageName } from '#lib/languages.ts';
	import { formatBytes, formatDuration, t, type Schemas } from '@kinovna/core';
	import { Badge, MediaBadges, SelectField, Switch, TextField } from '@kinovna/ui';
	import { CircleCheck, CircleX, TriangleAlert } from '@lucide/svelte';
	import ExternalCandidateList from './ExternalCandidateList.svelte';

	type Preview = Schemas['SourcePreview'];

	/** One analyzed source waiting for confirmation. */
	let {
		preview,
		choice = $bindable(),
		targets
	}: { preview: Preview; choice: PreviewChoice; targets: { value: string; label: string }[] } = $props();

	let name = $derived(preview.file_name ?? preview.source.rel_path ?? preview.source.url ?? '');
	/** Target choice: several options, or the single one that was not preselected (e.g. a new special). */
	const preselected = choice.target !== '';
	let chooseTarget = $derived(targets.length > 1 || (targets.length === 1 && !preselected));
</script>

<article class={['rounded-2xl border bg-surface p-5', preview.ok ? 'border-line' : 'border-danger/40']}>
	<header class="flex items-start gap-3">
		{#if preview.ok}
			<input
				type="checkbox"
				class="mt-1 size-4 accent-[var(--color-accent)]"
				bind:checked={choice.include}
				aria-label={name}
				disabled={preview.existing_file_id != null}
			/>
		{:else}
			<CircleX size={18} class="mt-0.5 shrink-0 text-danger" />
		{/if}
		<div class="min-w-0 flex-1">
			<p class="truncate font-medium text-text" title={name}>{name}</p>
			<p class="text-sm text-muted">
				{[formatDuration(preview.duration_ms), formatBytes(preview.plain_size ?? preview.size), preview.container?.toUpperCase(), preview.transform_id]
					.filter((v) => v && v !== '–')
					.join(' · ')}
			</p>
			{#if preview.error}<p class="mt-1 text-sm text-danger">{t('sources.failed')}: {preview.error}</p>{/if}
			<div class="mt-2"><MediaBadges badges={preview.badges} /></div>
		</div>
		{#if preview.ok}<CircleCheck size={18} class="text-success" />{/if}
	</header>

	{#if preview.warnings.length > 0}
		<ul class="mt-3 flex flex-col gap-1">
			{#each preview.warnings as warning (warning)}
				<li class="flex items-center gap-2 text-sm text-accent">
					<TriangleAlert size={14} class="shrink-0" />{t(`sources.warning.${warning}`)}
				</li>
			{/each}
		</ul>
	{/if}

	{#if preview.ok && choice.include}
		<div class="mt-4 grid gap-4 md:grid-cols-2">
			{#if chooseTarget}
				<SelectField label={t('sources.target')} options={[{ value: '', label: t('sources.chooseEpisode') }, ...targets]} bind:value={choice.target} />
			{/if}
			<TextField label={t('sources.label')} bind:value={choice.label} maxlength={64} />
		</div>
		{#if choice.target === NEW_EPISODE && choice.episode}
			<div class="mt-4 grid gap-4 sm:grid-cols-[7rem_7rem_1fr]">
				<TextField label={t('sources.newEpisodeSeason')} type="number" min="0" bind:value={choice.episode.season} />
				<TextField label={t('sources.newEpisodeNumber')} type="number" min="1" bind:value={choice.episode.number} />
				<TextField label={t('sources.newEpisodeTitle')} bind:value={choice.episode.title} maxlength={512} />
			</div>
		{/if}

		{#if preview.external_tracks.length > 0}
			<p class="mt-4 mb-2 text-xs font-semibold tracking-wider text-faint uppercase">{t('sources.externalTracks')}</p>
			<ExternalCandidateList candidates={preview.external_tracks} bind:selected={choice.external} />
		{/if}

		{#if preview.suggested_forced.length > 0}
			<p class="mt-4 mb-2 text-xs font-semibold tracking-wider text-faint uppercase">{t('sources.suggestedForced')}</p>
			{#each preview.suggested_forced as index (index)}
				{@const stream = preview.streams.find((s) => s.index === index)}
				<label class="flex items-center gap-3 text-sm">
					<input
						type="checkbox"
						class="size-4 accent-[var(--color-accent)]"
						checked={choice.forced.includes(index)}
						onchange={() => (choice.forced = choice.forced.includes(index) ? choice.forced.filter((i) => i !== index) : [...choice.forced, index])}
					/>
					#{index} · {languageName(stream?.language)} {stream?.title ?? ''}
				</label>
			{/each}
		{/if}

		{#if preview.warnings.includes('no_compatible_audio')}
			<div class="mt-4"><Switch label={t('sources.generateAudio')} bind:checked={choice.generateAudio} /></div>
		{/if}
	{/if}
</article>
