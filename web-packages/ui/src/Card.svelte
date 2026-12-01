<script lang="ts">
	import type { Snippet } from 'svelte';

	let {
		title,
		description,
		actions,
		children,
		class: className
	}: { title?: string; description?: string; actions?: Snippet; children: Snippet; class?: string } = $props();
</script>

<section class={['rounded-2xl border border-line bg-surface p-6', className]}>
	{#if title || actions}
		<header class="mb-5 flex items-start justify-between gap-4">
			<div>
				{#if title}<h2 class="text-base font-semibold text-text">{title}</h2>{/if}
				{#if description}<p class="mt-1 text-sm text-muted">{description}</p>{/if}
			</div>
			{#if actions}<div class="flex shrink-0 gap-2">{@render actions()}</div>{/if}
		</header>
	{/if}
	{@render children()}
</section>
