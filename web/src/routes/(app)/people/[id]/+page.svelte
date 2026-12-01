<script lang="ts">
	import ItemPoster from '#lib/components/ItemPoster.svelte';
	import { POSTER_GRID } from '#lib/items.ts';
	import { initials, rolesLabel } from '#lib/people.ts';
	import { session } from '#lib/session.ts';
	import { i18n, t } from '@kinovna/core';
	import { Badge, Button, EmptyState } from '@kinovna/ui';
	import { Clapperboard, ExternalLink, Library } from '@lucide/svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();

	let person = $derived(data.person);
	let expanded = $state(false);

	let dateFormat = $derived(new Intl.DateTimeFormat(i18n.locale, { dateStyle: 'long' }));

	/** `YYYY-MM-DD` → localized date (as a calendar date, no time zone shift). */
	function formatDay(day: string): string {
		const [y, m, d] = day.split('-').map(Number);
		return dateFormat.format(new Date(y, (m ?? 1) - 1, d ?? 1));
	}

	/** Age at death or today. */
	let age = $derived.by(() => {
		if (!person.birthday) return null;
		const [by, bm, bd] = person.birthday.split('-').map(Number);
		const end = person.deathday ? new Date(person.deathday) : new Date();
		let years = end.getFullYear() - by;
		if (end.getMonth() + 1 < bm || (end.getMonth() + 1 === bm && end.getDate() < bd)) years--;
		return years;
	});

	let knownFor = $derived(
		person.known_for && i18n.has(`people.known.${person.known_for.toLowerCase()}`)
			? t(`people.known.${person.known_for.toLowerCase()}`)
			: person.known_for
	);
</script>

<svelte:head><title>{person.name} · {session.serverName}</title></svelte:head>

<section class="mb-10 flex flex-col gap-8 md:flex-row">
	<div class="w-48 shrink-0 self-start overflow-hidden rounded-2xl border border-line bg-surface-2 md:w-56">
		{#if person.image}
			<img src="{person.image}&w=800" alt="" class="aspect-[2/3] w-full object-cover" />
		{:else}
			<div class="flex aspect-[2/3] items-center justify-center text-5xl font-semibold text-faint">{initials(person.name)}</div>
		{/if}
	</div>
	<div class="min-w-0 flex-1">
		{#if knownFor}<p class="text-xs font-semibold tracking-wider text-accent uppercase">{knownFor}</p>{/if}
		<h1 class="mt-1 text-3xl font-bold text-text md:text-4xl">{person.name}</h1>
		<dl class="mt-4 flex flex-wrap gap-x-8 gap-y-2 text-sm">
			{#if person.birthday}
				<div>
					<dt class="text-xs text-faint">{t('people.born')}</dt>
					<dd class="text-text">
						{formatDay(person.birthday)}{#if age !== null && !person.deathday}<span class="text-muted"> ({t('people.age', { age })})</span>{/if}
					</dd>
				</div>
			{/if}
			{#if person.deathday}
				<div>
					<dt class="text-xs text-faint">{t('people.died')}</dt>
					<dd class="text-text">
						{formatDay(person.deathday)}{#if age !== null}<span class="text-muted"> ({t('people.age', { age })})</span>{/if}
					</dd>
				</div>
			{/if}
			{#if person.place_of_birth}
				<div>
					<dt class="text-xs text-faint">{t('people.birthplace')}</dt>
					<dd class="text-text">{person.place_of_birth}</dd>
				</div>
			{/if}
		</dl>
		{#if person.biography}
			<p class={['mt-5 max-w-3xl leading-relaxed whitespace-pre-line text-text/90', !expanded && 'line-clamp-6']}>{person.biography}</p>
			<button class="mt-1 text-sm text-accent hover:underline" onclick={() => (expanded = !expanded)}>
				{expanded ? t('people.less') : t('people.more')}
			</button>
		{/if}
		<div class="mt-5 flex flex-wrap items-center gap-2">
			{#if person.credits.length > 0}
				<Button href="/library?person={person.id}">
					{#snippet icon()}<Library size={16} />{/snippet}
					{t('people.inLibrary')}
				</Button>
			{/if}
			{#if person.tmdb_id}
				<a href="https://www.themoviedb.org/person/{person.tmdb_id}" target="_blank" rel="noopener noreferrer">
					<Badge>TMDB <ExternalLink size={11} /></Badge>
				</a>
			{/if}
			{#if person.imdb_id}
				<a href="https://www.imdb.com/name/{person.imdb_id}" target="_blank" rel="noopener noreferrer">
					<Badge>IMDb <ExternalLink size={11} /></Badge>
				</a>
			{/if}
		</div>
	</div>
</section>

<h2 class="mb-4 text-lg font-semibold text-text">{t('people.titles', { count: person.credits.length })}</h2>
{#if person.credits.length > 0}
	<div class={POSTER_GRID}>
		{#each person.credits as credit (credit.item.id)}
			<div class="flex min-w-0 flex-col gap-1">
				<ItemPoster item={credit.item} />
				<p class="truncate px-0.5 text-xs text-muted" title={rolesLabel(credit.roles)}>{rolesLabel(credit.roles)}</p>
			</div>
		{/each}
	</div>
{:else}
	<EmptyState title={t('people.noTitles')}>
		{#snippet icon()}<Clapperboard size={40} />{/snippet}
	</EmptyState>
{/if}
