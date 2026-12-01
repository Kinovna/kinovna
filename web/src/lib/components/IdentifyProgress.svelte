<script lang="ts">
	import { t } from '@kinovna/core';
	import { Spinner } from '@kinovna/ui';

	/** Progress of the "Identify found files" job (0-1, `null` = unknown). */
	let { progress }: { progress: number | null | undefined } = $props();

	let percent = $derived(Math.round(Math.min(1, Math.max(0, progress ?? 0)) * 100));
</script>

<section class="mb-6 rounded-2xl border border-accent/50 bg-surface p-4" aria-live="polite">
	<div class="flex flex-wrap items-center gap-3">
		<span class="text-accent"><Spinner /></span>
		<p class="font-medium text-text">{t('pending.identifyRunning')}</p>
		<a class="text-sm text-muted underline-offset-2 hover:text-text hover:underline" href="/admin/tasks">{t('tasks.title')}</a>
		<p class="ml-auto text-sm text-muted tabular-nums">{t('pending.identifyProgress', { percent })}</p>
	</div>
	<div class="mt-3 h-2 overflow-hidden rounded-full bg-surface-2" role="progressbar" aria-valuemin={0} aria-valuemax={100} aria-valuenow={percent}>
		<div class="h-full rounded-full bg-accent transition-[width] duration-500" style:width="{percent}%"></div>
	</div>
</section>
