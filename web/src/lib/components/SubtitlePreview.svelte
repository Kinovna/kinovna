<script lang="ts">
	import { subtitleStyle } from '#lib/subtitle-style.svelte.ts';
	import { t } from '@kinovna/core';
	import { subtitleBottom, subtitleLineCss } from '@kinovna/player';

	/** Subtitle preview on a "picture" with the user's style (same CSS as the player). */
	let width = $state(640);
	let base = $derived(Math.round(Math.max(16, Math.min(40, width * 0.026))));
</script>

<div
	class="relative aspect-video w-full overflow-hidden rounded-xl border border-line bg-gradient-to-br from-slate-700 via-slate-800 to-slate-950"
	bind:clientWidth={width}
>
	<div
		class="absolute right-0 left-0 flex flex-col items-center px-[5%] text-center"
		style:bottom="{subtitleBottom(subtitleStyle.style)}%"
	>
		<span style={subtitleLineCss(subtitleStyle.style, base)}>{t('tracks.lookSample')}</span>
	</div>
</div>
