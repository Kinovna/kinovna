<script lang="ts">
	import { crewByJob, jobLabel } from '#lib/people.ts';
	import { t, type Schemas } from '@kinovna/core';
	import { Carousel } from '@kinovna/ui';
	import PersonCard from './PersonCard.svelte';

	/** Creators grouped by job and the cast row of a title detail. */
	let { cast, crew }: { cast: Schemas['CastDto'][]; crew: Schemas['CrewDto'][] } = $props();

	let groups = $derived(crewByJob(crew));
</script>

{#if groups.length > 0}
	<section class="mb-8">
		<dl class="grid gap-x-8 gap-y-3 sm:grid-cols-2 lg:grid-cols-3">
			{#each groups as group (group.job)}
				<div>
					<dt class="text-xs font-semibold tracking-wider text-faint uppercase">{jobLabel(group.job)}</dt>
					<dd class="mt-0.5 text-sm">
						{#each group.people as person, i (person.person_id)}
							{#if i > 0}<span class="text-faint">, </span>{/if}
							<a href="/people/{person.person_id}" class="text-text hover:text-accent">{person.name}</a>
						{/each}
					</dd>
				</div>
			{/each}
		</dl>
	</section>
{/if}

{#if cast.length > 0}
	<section class="mb-10">
		<h2 class="mb-3 text-lg font-semibold text-text">{t('people.cast')}</h2>
		<Carousel label={t('people.cast')} previousLabel={t('common.previous')} nextLabel={t('common.next')}>
			{#each cast as person (person.person_id)}
				<PersonCard personId={person.person_id} name={person.name} role={person.character} image={person.image} />
			{/each}
		</Carousel>
	</section>
{/if}
