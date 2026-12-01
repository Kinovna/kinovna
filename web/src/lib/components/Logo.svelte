<script lang="ts">
	import { t } from '@kinovna/core';

	let { size = 'md' }: { size?: 'md' | 'lg' } = $props();
</script>

<span class="inline-flex items-center gap-2.5">
	<svg viewBox="0 0 32 32" class={size === 'lg' ? 'size-10' : 'size-8'} aria-hidden="true">
		<rect width="32" height="32" rx="8" fill="var(--color-surface-2)" />
		<path
			d="M9 8v16M9 16l9-8M12.5 13.5 21 24"
			stroke="var(--color-accent)"
			stroke-width="3"
			stroke-linecap="round"
			stroke-linejoin="round"
			fill="none"
		/>
	</svg>
	<span class={['font-bold tracking-tight text-text', size === 'lg' ? 'text-2xl' : 'text-lg']}>{t('app.name')}</span>
</span>
