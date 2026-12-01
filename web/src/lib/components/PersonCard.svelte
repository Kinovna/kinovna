<script lang="ts">
	import { initials } from '#lib/people.ts';

	/** Person in the cast row: photo (or initials), name and role; leads to the person page. */
	let { personId, name, role = null, image = null }: { personId: string; name: string; role?: string | null; image?: string | null } =
		$props();
</script>

<a href="/people/{personId}" class="group flex w-32 shrink-0 flex-col gap-2 md:w-36">
	<div class="aspect-[2/3] overflow-hidden rounded-xl border border-line bg-surface-2 transition-colors group-hover:border-accent">
		{#if image}
			<img src="{image}&w=400" alt="" loading="lazy" class="size-full object-cover transition-transform duration-300 group-hover:scale-105" />
		{:else}
			<div class="flex size-full items-center justify-center text-2xl font-semibold text-faint">{initials(name)}</div>
		{/if}
	</div>
	<div class="min-w-0">
		<p class="truncate text-sm font-medium text-text group-hover:text-accent">{name}</p>
		{#if role}<p class="truncate text-xs text-muted">{role}</p>{/if}
	</div>
</a>
