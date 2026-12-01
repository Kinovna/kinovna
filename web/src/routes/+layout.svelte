<script lang="ts">
	import '../app.css';
	import favicon from '#lib/assets/favicon.svg';
	import { DialogHost } from '@kinovna/ui';
	import { navigating } from '$app/state';
	import type { LayoutProps } from './$types';

	let { children }: LayoutProps = $props();
</script>

<svelte:head>
	<link rel="icon" href={favicon} />
</svelte:head>

{#if navigating.to}
	<div class="fixed inset-x-0 top-0 z-50 h-0.5 overflow-hidden bg-accent/20" role="progressbar" aria-busy="true">
		<div class="h-full w-1/3 animate-[nav-progress_1s_ease-in-out_infinite] bg-accent"></div>
	</div>
{/if}

{@render children()}

<DialogHost />
