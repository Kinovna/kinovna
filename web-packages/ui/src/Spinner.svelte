<script lang="ts">
	import { LoaderCircle } from '@lucide/svelte';
	import { t } from '@kinovna/core';

	let { size = 20, label }: { size?: number; label?: string } = $props();
</script>

<LoaderCircle {size} class="animate-spin text-current" aria-label={label ?? t('common.loading')} />
