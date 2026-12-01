<script lang="ts">
	import type { Snippet } from 'svelte';
	import Logo from './Logo.svelte';

	/** Centered card for sign-in and the setup wizard. */
	let { title, subtitle, wide = false, children }: { title: string; subtitle?: string; wide?: boolean; children: Snippet } =
		$props();
</script>

<main class="flex min-h-screen flex-col items-center justify-center px-4 py-12">
	<div class="mb-8"><Logo size="lg" /></div>
	<div class={['w-full rounded-2xl border border-line bg-surface/90 p-8 shadow-2xl backdrop-blur', wide ? 'max-w-xl' : 'max-w-sm']}>
		<h1 class="text-xl font-semibold text-text">{title}</h1>
		{#if subtitle}<p class="mt-1 text-sm text-muted">{subtitle}</p>{/if}
		<div class="mt-6">{@render children()}</div>
	</div>
</main>
