<script lang="ts">
	import { providerName } from '#lib/external-ids.ts';
	import type { Schemas } from '@kinovna/core';
	import { ExternalLink } from '@lucide/svelte';

	/** External ids of a title (TMDB, IMDb, ids from plugins…), linked where the provider is known. */
	let { ids }: { ids: Schemas['ExternalIdDto'][] } = $props();
</script>

{#if ids.length > 0}
	<ul class="flex flex-wrap gap-1.5">
		{#each ids as id (id.provider)}
			<li>
				{#if id.url}
					<a
						class="inline-flex items-center gap-1 rounded-md border border-line bg-surface-2 px-2 py-0.5 text-xs text-muted hover:border-accent hover:text-text"
						href={id.url}
						target="_blank"
						rel="noreferrer"
						title={id.id}
					>
						<span class="font-medium text-text">{providerName(id.provider)}</span>
						<span class="font-mono">{id.id}</span>
						<ExternalLink size={11} />
					</a>
				{:else}
					<span class="inline-flex items-center gap-1 rounded-md border border-line bg-surface-2 px-2 py-0.5 text-xs text-muted">
						<span class="font-medium text-text">{providerName(id.provider)}</span>
						<span class="font-mono">{id.id}</span>
					</span>
				{/if}
			</li>
		{/each}
	</ul>
{/if}
