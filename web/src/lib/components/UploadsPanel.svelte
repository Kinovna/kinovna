<script lang="ts">
	import { uploads, type UploadTask } from '#lib/uploads.svelte.ts';
	import { formatBytes, t } from '@kinovna/core';
	import { ChevronDown, ChevronUp, CircleAlert, CircleCheck, CircleSlash, LoaderCircle, RotateCcw, Upload, X } from '@lucide/svelte';

	/** File upload progress (bottom left, toasts are on the right); runs across pages. */
	let collapsed = $state(false);

	let total = $derived(uploads.tasks.length);
	let sent = $derived(uploads.tasks.reduce((sum, task) => sum + (task.state === 'done' ? task.size : task.sent), 0));
	let size = $derived(uploads.tasks.reduce((sum, task) => sum + task.size, 0));
	let percent = $derived(size > 0 ? Math.round((sent / size) * 100) : 100);

	const taskPercent = (task: UploadTask) => (task.size > 0 ? (task.sent / task.size) * 100 : task.state === 'done' ? 100 : 0);

	/** Closing the page interrupts uploads: the browser asks. */
	function onbeforeunload(event: BeforeUnloadEvent) {
		if (uploads.active.length > 0) {
			event.preventDefault();
			event.returnValue = t('uploads.leave');
		}
	}
</script>

<svelte:window {onbeforeunload} />

{#if total > 0}
	<section
		class="fixed bottom-4 left-4 z-40 flex w-96 max-w-[calc(100%-2rem)] flex-col overflow-hidden rounded-2xl border border-line bg-surface shadow-2xl lg:left-68"
		aria-label={t('uploads.title')}
	>
		<header class="flex items-center gap-3 px-4 py-3">
			<div class="flex size-8 shrink-0 items-center justify-center rounded-lg bg-accent/15 text-accent">
				{#if uploads.active.length > 0}<LoaderCircle size={16} class="animate-spin" />{:else}<Upload size={16} />{/if}
			</div>
			<div class="min-w-0 flex-1">
				<p class="text-sm font-semibold text-text">{t('uploads.title')}</p>
				<p class="text-xs text-muted tabular-nums">
					{t('uploads.summary', { done: uploads.done, total })} · {formatBytes(sent)} / {formatBytes(size)}
				</p>
			</div>
			<button
				class="rounded-lg p-1.5 text-muted hover:bg-surface-2 hover:text-text"
				aria-label={collapsed ? t('uploads.expand') : t('uploads.collapse')}
				onclick={() => (collapsed = !collapsed)}
			>
				{#if collapsed}<ChevronUp size={16} />{:else}<ChevronDown size={16} />{/if}
			</button>
			{#if uploads.active.length > 0}
				<button class="rounded-lg p-1.5 text-muted hover:bg-surface-2 hover:text-danger" aria-label={t('uploads.cancelAll')} title={t('uploads.cancelAll')} onclick={() => uploads.cancelAll()}>
					<CircleSlash size={16} />
				</button>
			{:else}
				<button class="rounded-lg p-1.5 text-muted hover:bg-surface-2 hover:text-text" aria-label={t('uploads.clear')} title={t('uploads.clear')} onclick={() => uploads.clear()}>
					<X size={16} />
				</button>
			{/if}
		</header>
		<div class="h-1 bg-surface-2"><div class="h-full bg-accent transition-[width]" style:width="{percent}%"></div></div>

		{#if !collapsed}
			<ul class="max-h-72 overflow-y-auto py-1">
				{#each uploads.tasks as task (task.key)}
					<li class="group flex items-center gap-3 px-4 py-2">
						<span class="shrink-0">
							{#if task.state === 'done'}<CircleCheck size={16} class="text-success" />
							{:else if task.state === 'failed'}<CircleAlert size={16} class="text-danger" />
							{:else if task.state === 'cancelled'}<CircleSlash size={16} class="text-faint" />
							{:else if task.state === 'uploading'}<LoaderCircle size={16} class="animate-spin text-accent" />
							{:else}<Upload size={16} class="text-faint" />{/if}
						</span>
						<div class="min-w-0 flex-1">
							<p class="truncate text-sm text-text" title={task.name}>{task.name}</p>
							{#if task.state === 'uploading'}
								<div class="mt-1 h-1 overflow-hidden rounded-full bg-surface-2">
									<div class="h-full rounded-full bg-accent transition-[width]" style:width="{taskPercent(task)}%"></div>
								</div>
							{/if}
							<p class={['truncate text-xs tabular-nums', task.state === 'failed' ? 'text-danger' : 'text-faint']} title={task.error || undefined}>
								{#if task.state === 'failed'}{task.error || t('uploads.failed')}
								{:else if task.state === 'uploading'}{formatBytes(task.sent)} / {formatBytes(task.size)}
								{:else}{t(`uploads.${task.state}`)} · {formatBytes(task.size)}{/if}
							</p>
						</div>
						{#if task.state === 'failed'}
							<button class="rounded-lg p-1 text-muted hover:bg-surface-2 hover:text-text" aria-label={t('uploads.retry')} title={t('uploads.retry')} onclick={() => uploads.retry(task)}>
								<RotateCcw size={14} />
							</button>
						{:else if !task.finished}
							<button
								class="rounded-lg p-1 text-muted opacity-0 group-hover:opacity-100 hover:bg-surface-2 hover:text-danger focus:opacity-100"
								aria-label={t('uploads.cancel')}
								title={t('uploads.cancel')}
								onclick={() => uploads.cancel(task)}
							>
								<X size={14} />
							</button>
						{/if}
					</li>
				{/each}
			</ul>
		{/if}
	</section>
{/if}
