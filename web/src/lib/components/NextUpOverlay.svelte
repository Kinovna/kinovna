<script lang="ts">
	import { t } from '@kinovna/core';
	import { Button } from '@kinovna/ui';
	import { SkipForward } from '@lucide/svelte';
	import { goto } from '$app/navigation';

	/** "Next episode in 10 s" after an episode ends; continues automatically unless dismissed. */
	let { nextId, ondismiss }: { nextId: string; ondismiss: () => void } = $props();

	const SECONDS = 10;
	let remaining = $state(SECONDS);

	const next = () => goto(`/watch/${nextId}`, { replace: true });

	function countdown(_node: HTMLElement) {
		const timer = setInterval(() => {
			remaining -= 1;
			if (remaining <= 0) {
				clearInterval(timer);
				void next();
			}
		}, 1000);
		return () => clearInterval(timer);
	}
</script>

<div class="absolute right-6 bottom-24 z-20 flex flex-col gap-3 rounded-2xl border border-line bg-surface/95 p-5 shadow-2xl backdrop-blur" {@attach countdown}>
	<p class="text-sm text-muted">{t('player.nextIn', { seconds: remaining })}</p>
	<div class="flex gap-2">
		<Button variant="primary" onclick={next}>
			{#snippet icon()}<SkipForward size={16} />{/snippet}
			{t('player.nextEpisode')}
		</Button>
		<Button variant="ghost" onclick={ondismiss}>{t('player.cancel')}</Button>
	</div>
</div>
