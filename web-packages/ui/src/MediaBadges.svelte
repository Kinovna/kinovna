<script lang="ts">
	import Badge from './Badge.svelte';

	/** Server-generated version badges ("4K", "DV P8", "TrueHD Atmos 7.1", …) with a tone by kind. */
	let { badges }: { badges: string[] } = $props();

	function tone(badge: string) {
		if (/^(8K|4K|1440p|1080p|720p|SD)$/.test(badge)) return 'neutral';
		if (/^(DV|HDR|HLG)/.test(badge)) return 'accent';
		if (/Atmos|DTS:X|Auro/.test(badge)) return 'info';
		return 'neutral';
	}
</script>

{#if badges.length > 0}
	<div class="flex flex-wrap gap-1">
		{#each badges as badge (badge)}
			<Badge tone={tone(badge)}>{badge}</Badge>
		{/each}
	</div>
{/if}
