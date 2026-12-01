<script lang="ts">
	import TaskCard from '#lib/components/TaskCard.svelte';
	import { liveReload } from '#lib/live.svelte.ts';
	import { session } from '#lib/session.ts';
	import { i18n, t } from '@kinovna/core';
	import { PageHeader } from '@kinovna/ui';
	import { invalidate } from '$app/navigation';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();

	// known categories first, then whatever extensions bring
	let categories = $derived(
		[...new Set(['library', 'maintenance', 'plugins', ...data.tasks.map((task) => task.category)])].map((id) => ({
			id,
			tasks: data.tasks.filter((task) => task.category === id)
		}))
	);
	let anyRunning = $derived(data.tasks.some((task) => task.running));

	const reload = () => invalidate('kinovna:tasks');
	liveReload(['task_started', 'task_finished', 'job_started', 'job_finished', 'job_failed'], 'kinovna:tasks');

	// live progress while something runs
	$effect(() => {
		if (!anyRunning) return;
		const timer = setInterval(reload, 2000);
		return () => clearInterval(timer);
	});
</script>

<svelte:head><title>{t('tasks.title')} · {session.serverName}</title></svelte:head>

<PageHeader title={t('tasks.title')} description={t('tasks.description')} />

{#each categories as category (category.id)}
	{#if category.tasks.length > 0}
		<h2 class="mb-3 text-xs font-semibold tracking-wider text-faint uppercase">{i18n.has(`tasks.category.${category.id}`) ? t(`tasks.category.${category.id}`) : category.id}</h2>
		<div class="mb-8 grid gap-4 xl:grid-cols-2">
			{#each category.tasks as task (task.id)}
				<TaskCard {task} onchange={reload} />
			{/each}
		</div>
	{/if}
{/each}
